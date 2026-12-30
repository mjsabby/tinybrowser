//! `Reflect` and `Proxy`.

use super::*;

fn target(vm: &mut Vm, a: Args, name: &str) -> JsResult<ObjId> {
    match a.get(vm, 0).as_object() {
        Some(o) => Ok(o),
        None => vm.type_error(format!("Reflect.{name} called on non-object")),
    }
}

pub(super) fn init(vm: &mut Vm) {
    let r = vm.new_object();
    vm.tag(r, "Reflect");
    vm.set_global("Reflect", Value::object(r));
    vm.methods(
        r,
        &[
            ("apply", 3, |vm, a| {
                let (f, this, list) = (a.get(vm, 0), a.get(vm, 1), a.get(vm, 2));
                let list = vm.list_from_array_like(list)?;
                vm.call_open(f, this, &list)
            }),
            ("construct", 2, |vm, a| {
                let (f, list) = (a.get(vm, 0), a.get(vm, 1));
                let nt = if a.len() > 2 { a.get(vm, 2) } else { f };
                if !vm.is_constructor(f) || !vm.is_constructor(nt) {
                    let bad = if vm.is_constructor(f) { nt } else { f };
                    let t = vm.brief(bad);
                    return vm.type_error(format!("{t} is not a constructor"));
                }
                let list = vm.list_from_array_like(list)?;
                vm.construct(f, &list, nt)
            }),
            ("defineProperty", 3, |vm, a| {
                let o = target(vm, a, "defineProperty")?;
                let (k, d) = (a.get(vm, 1), a.get(vm, 2));
                let k = vm.to_key(k)?;
                let d = vm.to_descriptor(d)?;
                Ok(Value::bool(vm.define_own(o, k, d)?))
            }),
            ("deleteProperty", 2, |vm, a| {
                let (o, k) = (target(vm, a, "deleteProperty")?, a.get(vm, 1));
                let k = vm.to_key(k)?;
                Ok(Value::bool(vm.delete_obj(o, k)?))
            }),
            ("get", 2, |vm, a| {
                let (o, k) = (target(vm, a, "get")?, a.get(vm, 1));
                let k = vm.to_key(k)?;
                let receiver = if a.len() > 2 { a.get(vm, 2) } else { Value::object(o) };
                vm.get_obj(o, k, receiver)
            }),
            ("set", 3, |vm, a| {
                let (o, k, v) = (target(vm, a, "set")?, a.get(vm, 1), a.get(vm, 2));
                let k = vm.to_key(k)?;
                let receiver = if a.len() > 3 { a.get(vm, 3) } else { Value::object(o) };
                Ok(Value::bool(vm.set_obj(o, k, v, receiver)?))
            }),
            ("getOwnPropertyDescriptor", 2, |vm, a| {
                let (o, k) = (target(vm, a, "getOwnPropertyDescriptor")?, a.get(vm, 1));
                let k = vm.to_key(k)?;
                Ok(match vm.get_own(o, k)? {
                    Some(p) => vm.describe_prop(p),
                    None => Value::UNDEFINED,
                })
            }),
            ("getPrototypeOf", 1, |vm, a| {
                let o = target(vm, a, "getPrototypeOf")?;
                Ok(vm.proto_of(o)?.map_or(Value::NULL, Value::object))
            }),
            ("setPrototypeOf", 2, |vm, a| {
                let (o, p) = (target(vm, a, "setPrototypeOf")?, a.get(vm, 1));
                if !p.is_object() && !p.is_null() {
                    return vm.type_error("Object prototype may only be an Object or null");
                }
                Ok(Value::bool(vm.set_proto_of(o, p.as_object())?))
            }),
            ("has", 2, |vm, a| {
                let (o, k) = (target(vm, a, "has")?, a.get(vm, 1));
                let k = vm.to_key(k)?;
                Ok(Value::bool(vm.has_property(o, k)?))
            }),
            ("isExtensible", 1, |vm, a| {
                let o = target(vm, a, "isExtensible")?;
                Ok(Value::bool(vm.is_extensible(o)?))
            }),
            ("preventExtensions", 1, |vm, a| {
                let o = target(vm, a, "preventExtensions")?;
                Ok(Value::bool(vm.prevent_extensions(o)?))
            }),
            ("ownKeys", 1, |vm, a| {
                let o = target(vm, a, "ownKeys")?;
                let keys = vm.own_keys(o)?;
                let list = keys.into_iter().map(|k| vm.heap.key_to_value(k)).collect();
                Ok(vm.new_array(list))
            }),
        ],
    );

    let c = vm.native_fn(
        "Proxy",
        2,
        |vm, a| {
            if !a.is_construct() {
                return vm.type_error("Constructor Proxy requires 'new'");
            }
            create(vm, a)
        },
        true,
    );
    vm.set_global("Proxy", Value::object(c));
    vm.methods(
        c,
        &[("revocable", 2, |vm, a| {
            let p = create(vm, a)?;
            let revoke = vm.native_closure(
                "",
                0,
                |vm, a| {
                    if let Some(o) = vm.captured(a, 0).as_object() {
                        if let Kind::Proxy(p) = &mut vm.heap[o].kind {
                            p.target = Value::NULL;
                            p.handler = Value::NULL;
                        }
                    }
                    Ok(Value::UNDEFINED)
                },
                vec![p],
            );
            let o = vm.new_object();
            vm.heap.define(o, names::PROXY.into(), p, attr::ALL);
            vm.heap.define(o, names::REVOKE.into(), revoke, attr::ALL);
            Ok(Value::object(o))
        })],
    );
}

fn create(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (target, handler) = (a.get(vm, 0), a.get(vm, 1));
    if !target.is_object() || !handler.is_object() {
        return vm.type_error("Cannot create proxy with a non-object as target or handler");
    }
    let data = ProxyData { target, handler, callable: vm.is_callable(target), ctor: vm.is_constructor(target) };
    let shape = vm.heap.exotic_shape(None);
    Ok(Value::object(vm.heap.alloc(Object::new(shape, Kind::Proxy(Box::new(data))))))
}
