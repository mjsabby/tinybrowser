//! What the user does.

use crate::forms::File;
use crate::page::Page;
use tb_dom::NodeId;
use tb_js::{Marker, Value, Vm};
use tb_paint::Handle;

#[derive(Default)]
pub(crate) struct Input {
    pub autofocus: Option<NodeId>,
    pub target: Option<NodeId>,
    pub focus: Option<NodeId>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}
#[derive(Clone, Copy, Debug)]
pub enum Button {
    Left,
}
#[derive(Clone, Copy, Debug)]
pub enum PointerKind {
    Mouse,
}
#[derive(Clone, Copy, Debug)]
pub enum PointerPhase {
    Move,
}
#[derive(Clone, Debug)]
pub struct PointerEvent {
    pub x: f32,
}
#[derive(Clone, Debug)]
pub struct Key {
    pub key: String,
}

impl Input {
    pub fn trace(&self, _m: &mut Marker) {}
    pub fn caret_is_on(&self, _now: f64) -> bool {
        true
    }
    pub fn handle(&self, p: &Page, _node: NodeId, _vertical: bool) -> Handle {
        if p.shared.config.scrollbars { Handle::Idle } else { Handle::Hidden }
    }
    pub fn next_change(&self, _p: &Page) -> Option<f64> {
        None
    }
}
impl Page {
    pub fn input_removed(&mut self, _n: NodeId) {}
}
pub(crate) fn pointer(_vm: &mut Vm, _e: &PointerEvent) -> bool {
    false
}
pub(crate) fn wheel(_vm: &mut Vm, _at: (f32, f32), _by: (f32, f32), _k: Modifiers) -> bool {
    false
}
pub(crate) fn key(_vm: &mut Vm, _k: &Key) -> bool {
    false
}
pub(crate) fn text(_vm: &mut Vm, _t: &str) {}
pub(crate) fn compose(_vm: &mut Vm, _t: &str, _s: Option<(usize, usize)>) {}
pub(crate) fn paste(_vm: &mut Vm, _t: &str) {}
pub(crate) fn choose_files(_vm: &mut Vm, _f: Vec<File>) {}
pub(crate) fn focus_window(_vm: &mut Vm, _on: bool) {}
pub(crate) fn after_layout(_vm: &mut Vm) {}
pub(crate) fn focus(_vm: &mut Vm, _n: Option<NodeId>, _visible: bool) {}
pub(crate) fn activate(_vm: &mut Vm, _n: NodeId, _event: Value) {}

/// The control that a label belongs to.
pub(crate) fn labelled(doc: &tb_dom::Document, label: NodeId) -> Option<NodeId> {
    use tb_dom::names;
    let e = doc.element(label).filter(|e| e.is_html(names::LABEL))?;
    let can = |n: &NodeId| {
        let Some(e) = doc.element(*n) else { return false };
        let kind = Kind::of_element(e);
        kind.is_some_and(|k| k != Kind::Hidden)
            || e.is_html(names::BUTTON)
            || e.is_html(names::METER)
            || e.is_html(names::OUTPUT)
            || e.is_html(names::PROGRESS)
    };
    match e.attribute(names::FOR) {
        Some(id) => doc.by_id(id).filter(can),
        None => doc.descendants(label).find(can),
    }
}
pub(crate) fn inner_scroll(_p: &Page, _n: NodeId) -> Option<((f32, f32), (f32, f32))> {
    None
}
pub(crate) fn set_inner_scroll(_p: &mut Page, _n: NodeId, _x: f32, _y: f32) {}
pub(crate) fn set_capture(_p: &mut Page, _n: NodeId, _id: i32, _on: bool) -> bool {
    false
}
pub(crate) fn has_capture(_p: &mut Page, _n: NodeId, _id: i32) -> bool {
    false
}
pub(crate) fn focus_by_script(_vm: &mut Vm, _n: NodeId) {}
pub(crate) fn click(_vm: &mut Vm, _n: NodeId) {}
pub(crate) fn open_picker(_vm: &mut Vm, _n: NodeId) {}
pub(crate) fn report_validity(_vm: &mut Vm, _n: NodeId) -> bool {
    false
}
pub(crate) fn send_form(_vm: &mut Vm, _n: NodeId, _by: Option<NodeId>) {}
pub(crate) fn submit(_vm: &mut Vm, _n: NodeId, _by: Option<NodeId>) {}
pub(crate) fn command(_vm: &mut Vm, _n: &str) -> bool {
    false
}
impl Input {
    pub fn window_has_focus(&self) -> bool {
        true
    }
}
use crate::forms::Kind;
impl Page {
    /// The position in a text that is nearest to a point of the window.
    pub fn text_position(&self, x: f32, y: f32) -> Option<crate::js::range::Edge> {
        let k = self.scale();
        let q = tb_gfx::pt(x * k, y * k);
        let scene = &self.scene;
        let far = |a: f32, b: f32, v: f32| (a - v).max(v - b).max(0.0);
        let nearest = scene
            .targets
            .iter()
            .filter(|t| t.spot == tb_paint::Spot::Text)
            .map(|t| {
                let r = scene.states[t.state as usize].transform.apply_rect(&t.shape.bounds());
                ((far(r.y, r.bottom(), q.y), far(r.x, r.right(), q.x)), t.id)
            })
            .min_by(|a, b| a.0.0.total_cmp(&b.0.0).then(a.0.1.total_cmp(&b.0.1)))?;
        let at = self.geometry(|g| g.to_box(nearest.1, tb_gfx::pt(x, y)))?;
        let (node, byte) = self.layout.text_at(nearest.1, at.x, at.y)?;
        Some(crate::js::range::Edge::text(node, byte))
    }
}
