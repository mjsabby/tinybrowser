//! `Symbol`.

use super::*;
use crate::heap::SymbolData;
use crate::names::sym;

fn this_symbol(vm: &mut Vm, a: Args) -> JsResult<SymId> {
    let v = a.this(vm);
    let v = match v.as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::Primitive(p)) => *p,
        _ => v,
    };
    match v.as_symbol() {
        Some(s) => Ok(s),
        None => vm.type_error("not a symbol"),
    }
}

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.symbol_proto;
    let c = vm.constructor(
        "Symbol",
        0,
        |vm, a| {
            if a.is_construct() {
                return vm.type_error("Symbol is not a constructor");
            }
            let d = a.get(vm, 0);
            let d = if d.is_undefined() { None } else { Some(vm.to_str(d)?) };
            Ok(Value::symbol(vm.heap.new_symbol(d)))
        },
        p,
    );
    for i in 0..names::SYMBOLS.len() {
        let name = names::SYMBOLS[i].trim_start_matches("Symbol.");
        let key = vm.heap.key(name);
        vm.heap.define(c, key, Value::symbol(SymId(i as u32)), 0);
    }
    vm.methods(
        c,
        &[
            ("for", 1, |vm, a| {
                let k = a.get(vm, 0);
                let k = vm.to_str(k)?;
                let k = vm.heap.intern(k);
                if let Some(&s) = vm.symbols.get(&k) {
                    return Ok(Value::symbol(s));
                }
                let s = vm.heap.alloc_symbol(SymbolData { description: Some(k), private: false, registered: true });
                vm.symbols.insert(k, s);
                Ok(Value::symbol(s))
            }),
            ("keyFor", 1, |vm, a| {
                let v = a.get(vm, 0);
                let Some(s) = v.as_symbol() else {
                    let t = vm.brief(v);
                    return vm.type_error(format!("{t} is not a symbol"));
                };
                let d = &vm.heap[s];
                Ok(if d.registered { d.description.map_or(Value::UNDEFINED, Value::string) } else { Value::UNDEFINED })
            }),
        ],
    );
    vm.methods(
        p,
        &[
            ("toString", 0, |vm, a| {
                let s = this_symbol(vm, a)?;
                let t = vm.heap.key_to_string(s.into());
                Ok(vm.str(&t))
            }),
            ("valueOf", 0, |vm, a| Ok(Value::symbol(this_symbol(vm, a)?))),
        ],
    );
    let get_description: NativeFn = |vm, a| {
        let s = this_symbol(vm, a)?;
        Ok(vm.heap[s].description.map_or(Value::UNDEFINED, Value::string))
    };
    vm.accessor(p, "description", get_description, None, attr::C);
    vm.tag(p, "Symbol");
    let f = vm.native("[Symbol.toPrimitive]", 1, |vm, a| Ok(Value::symbol(this_symbol(vm, a)?)));
    vm.heap.define(p, sym::TO_PRIMITIVE.into(), Value::object(f), attr::C);
}
