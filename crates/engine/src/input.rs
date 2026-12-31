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
