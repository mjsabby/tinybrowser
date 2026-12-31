use tb_dom::{Atom, Namespace, NodeId};
use tb_js::Marker;
use tb_js::Vm;
#[derive(Default)]
pub(crate) struct CustomElements;
impl CustomElements {
    pub fn trace(&self, _: &mut Marker) {}
}
pub(crate) fn interface_of(_: Namespace, _: Atom) -> &'static str {
    "Element"
}
pub(crate) fn upgrade(_: &mut Vm) -> bool {
    false
}
pub(crate) fn toggles(_: &mut Vm) -> bool {
    false
}
pub(crate) fn image_settled(_: &mut Vm, _: NodeId, _: bool) {}
pub(crate) fn install(_: &mut Vm) {}
