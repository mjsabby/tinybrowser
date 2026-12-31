use tb_js::Vm;
use tb_js::{HostClass, Marker};
#[derive(Default)]
pub(crate) struct Frames;
impl Frames {
    pub fn trace(&self, _: &mut Marker) {}
    pub fn is_empty(&self) -> bool {
        true
    }
}
#[derive(Default)]
pub(crate) struct Storages;
#[derive(Default)]
pub(crate) struct History;
impl History {
    pub fn trace(&self, _: &mut Marker) {}
}
pub(crate) const STORAGE: HostClass = HostClass { name: "Storage", get: None, set: None, delete: None, keys: None };
pub(crate) fn install(_: &mut Vm) {}
pub(crate) fn run_prelude(_: &mut Vm) {}
pub(crate) fn resized(_: &mut Vm) {}
pub(crate) fn send_scroll_events(vm: &mut Vm) {
    super::page(vm).scrolled.clear();
}
pub(crate) fn run_frames(_: &mut Vm) {}
pub(crate) fn leave(_: &mut Vm) {}
pub(crate) fn go(_: &mut Vm, _: isize) -> bool {
    false
}
pub(crate) fn can_go(_: &mut Vm, _: isize) -> bool {
    false
}
