use tb_js::Vm;
pub(crate) fn install(_: &mut Vm) {}
impl super::Js {
    pub fn is_parsed_document(&self, _: tb_dom::NodeId) -> bool {
        false
    }
}
