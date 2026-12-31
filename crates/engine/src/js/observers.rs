use tb_dom::{Change, NodeId};
use tb_js::Marker;
use tb_js::Vm;
#[derive(Default)]
pub(crate) struct Observers;
impl Observers {
    pub fn trace(&self, _: &mut Marker) {}
    pub fn nodes(&self, _: &mut Vec<NodeId>) {}
    pub fn is_waiting(&self) -> bool {
        false
    }
}
impl crate::page::Page {
    pub fn record(&mut self, _: &[Change]) {}
}
pub(crate) fn deliver_mutations(_: &mut Vm) -> bool {
    false
}
pub(crate) fn deliver_sizes(_: &mut Vm) {}
pub(crate) fn deliver_intersections(_: &mut Vm) {}
pub(crate) fn install(_: &mut Vm) {}
