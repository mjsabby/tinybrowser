use tb_js::HostClass;
use tb_js::Vm;
pub(crate) const DATASET: HostClass =
    HostClass { name: "DOMStringMap", get: None, set: None, delete: None, keys: None };
pub(crate) const CLASSES: HostClass =
    HostClass { name: "DOMTokenList", get: None, set: None, delete: None, keys: None };
pub(crate) const ATTRIBUTES: HostClass =
    HostClass { name: "NamedNodeMap", get: None, set: None, delete: None, keys: None };
pub(crate) fn install(_: &mut Vm) {}
