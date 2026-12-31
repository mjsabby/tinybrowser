use tb_js::HostClass;
use tb_js::Vm;
#[derive(Default)]
pub(crate) struct NameCache;
pub(crate) const CLASS: HostClass =
    HostClass { name: "CSSStyleDeclaration", get: None, set: None, delete: None, keys: None };
pub(crate) fn parse_length(_: &crate::page::Page, _: &str) -> Option<f32> {
    None
}
pub(crate) fn install(_: &mut Vm) {}
