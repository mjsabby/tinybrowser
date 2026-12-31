use tb_js::Vm;
pub(crate) fn install(vm: &mut Vm) {
    for n in [
        "Node",
        "Element",
        "Text",
        "Comment",
        "DocumentType",
        "DocumentFragment",
        "Document",
        "HTMLDocument",
        "DOMException",
    ] {
        super::interface(vm, n, None, None);
    }
}
