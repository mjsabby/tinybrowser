//! `structuredClone`.

use super::*;
use crate::ordered::OrderedMap;
use std::collections::HashMap;

const MAX_DEPTH: usize = 1000;

pub fn structured_clone(vm: &mut Vm, v: Value) -> JsResult<Value> {
    vm.without_gc(|vm| clone(vm, v, &mut HashMap::new(), 0))
}

fn fail<T>(vm: &mut Vm, what: &str) -> JsResult<T> {
    let t = vm.throw(ErrorType::Error, &format!("{what} could not be cloned."));
    if let Some(o) = t.0.as_object() {
        let name = vm.str("DataCloneError");
        vm.heap.define(o, names::NAME.into(), name, attr::HIDDEN);
    }
    Err(t)
}

fn clone(vm: &mut Vm, v: Value, seen: &mut HashMap<ObjId, ObjId>, depth: usize) -> JsResult<Value> {
    let Some(o) = v.as_object() else {
        return if v.is_symbol() { fail(vm, "Symbol()") } else { Ok(v) };
    };
    if let Some(&c) = seen.get(&o) {
        return Ok(Value::object(c));
    }
    if depth > MAX_DEPTH || crate::stack::is_low() {
        return vm.range_error("Maximum call stack size exceeded");
    }
    let object = vm.realm.object_proto;
    let r = &vm.realm;
    let (proto, kind) = match &vm.heap[o].kind {
        Kind::Ordinary | Kind::Indexed(_) | Kind::Arguments(_) | Kind::Iter(_) => (object, Kind::Ordinary),
        Kind::Array(_) | Kind::SparseArray(_) => (r.array_proto, Kind::Array(Vec::new())),
        Kind::Primitive(p) => {
            let p = *p;
            if p.is_symbol() {
                return fail(vm, "#<Symbol>");
            }
            (vm.primitive_proto(p).unwrap_or(object), Kind::Primitive(p))
        }
        Kind::Date(t) => (r.date_proto, Kind::Date(*t)),
        Kind::RegExp(d) => {
            let (s, f, p) = (d.source, d.flags, d.program.clone());
            let proto = vm.realm.regexp_proto;
            return Ok(vm.new_regexp(proto, s, f, p));
        }
        Kind::Map(_) => (r.map_proto, Kind::Map(Box::new(OrderedMap::new(true)))),
        Kind::Set(_) => (r.set_proto, Kind::Set(Box::new(OrderedMap::new(false)))),
        Kind::ArrayBuffer(b) => (r.array_buffer_proto, Kind::ArrayBuffer(b.clone())),
        Kind::TypedArray(t) | Kind::DataView(t) => {
            let t = *t;
            let is_view = matches!(vm.heap[o].kind, Kind::DataView(_));
            let b = clone(vm, Value::object(t.buffer), seen, depth + 1)?;
            let t = TypedArray { buffer: b.as_object().unwrap_or(t.buffer), ..t };
            if is_view {
                (vm.realm.data_view_proto, Kind::DataView(t))
            } else {
                (vm.realm.typed_protos[t.ty as usize], Kind::TypedArray(t))
            }
        }
        Kind::Error => {
            let name = vm.get(v, names::NAME.into())?;
            let name = if name.is_string() { vm.to_text(name)? } else { String::new() };
            let ty = ErrorType::ALL.iter().find(|t| t.name() == name).copied().unwrap_or(ErrorType::Error);
            let e = vm.heap.new_object(Some(vm.realm.error_protos[ty as usize]), Kind::Error);
            seen.insert(o, e);
            for k in [names::STACK, names::MESSAGE, names::CAUSE] {
                if let Some(p) = vm.heap.get_own(o, k.into()).filter(|p| p.attrs & attr::ACCESSOR == 0) {
                    let c = clone(vm, p.value, seen, depth + 1)?;
                    vm.heap.define(e, k.into(), c, attr::HIDDEN);
                }
            }
            return Ok(Value::object(e));
        }
        _ => {
            let what = if vm.is_callable(v) { inspect::inspect(vm, v) } else { "#<Object>".into() };
            return fail(vm, &what);
        }
    };
    let copy = vm.heap.new_object(Some(proto), kind);
    seen.insert(o, copy);
    match &vm.heap[o].kind {
        Kind::Map(m) => {
            for (k, v) in m.iter().collect::<Vec<_>>() {
                let k = vm.unmap_key(k);
                let k = clone(vm, k, seen, depth + 1)?;
                let v = clone(vm, v, seen, depth + 1)?;
                let k = vm.map_key(k);
                if let Kind::Map(m) = &mut vm.heap[copy].kind {
                    m.insert(k, v);
                }
            }
        }
        Kind::Set(m) => {
            for (k, _) in m.iter().collect::<Vec<_>>() {
                let k = vm.unmap_key(k);
                let k = clone(vm, k, seen, depth + 1)?;
                let k = vm.map_key(k);
                if let Kind::Set(m) = &mut vm.heap[copy].kind {
                    m.insert(k, k);
                }
            }
        }
        Kind::Array(items) if items.iter().all(|v| !v.is_object() && !v.is_symbol()) => {
            let items = items.clone();
            vm.heap.charge(items.len() * 8);
            vm.heap[copy].kind = Kind::Array(items);
        }
        Kind::Ordinary | Kind::Indexed(_) | Kind::Array(_) | Kind::SparseArray(_) | Kind::Arguments(_) => {
            if let Some(n) = vm.heap.array_len(o) {
                vm.heap.set_array_len(copy, n);
            }
            for k in vm.enumerable_keys(o)? {
                let v = vm.get(v, k)?;
                let c = clone(vm, v, seen, depth + 1)?;
                vm.heap.define(copy, k, c, attr::ALL);
            }
        }
        _ => {}
    }
    Ok(Value::object(copy))
}
