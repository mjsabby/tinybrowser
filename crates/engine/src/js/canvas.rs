use tb_dom::{Document, NodeId};
use tb_js::Vm;
#[derive(Default)]
pub(crate) struct Canvases;
impl Canvases {
    pub fn resized(&mut self, _: &Document, _: NodeId) {}
    pub fn remove(&mut self, _: NodeId) {}
    pub fn image(&self, _: NodeId) -> Option<tb_gfx::Image> {
        None
    }
}
pub(crate) fn install(_: &mut Vm) {}
