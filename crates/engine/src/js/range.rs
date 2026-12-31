use tb_dom::{Document, NodeId};
use tb_js::Vm;
#[derive(Default)]
pub(crate) struct Selection;
impl Selection {
    pub fn nodes(&self) -> Vec<NodeId> {
        Vec::new()
    }
    pub fn part_of(&self, _: &Document, _: NodeId) -> Option<(u32, u32)> {
        None
    }
}
pub(crate) fn install(_: &mut Vm) {}
