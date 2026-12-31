use tb_js::HostClass;
use tb_js::Vm;
pub(crate) const CLASS: HostClass = HostClass { name: "List", get: None, set: None, delete: None, keys: None };
pub(crate) fn install(_: &mut Vm) {}
