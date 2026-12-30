//! `Object`.

use super::*;
use crate::names::sym;

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.object_proto;
    let c = vm.constructor("Object", 1, construct, p);
    vm.methods(
        c,
        &[
            ("assign", 2, assign),
            ("create", 2, create),
            ("defineProperty", 3, define_property),
            ("defineProperties", 2, |vm, a| {
                let (o, props) = (a.get(vm, 0), a.get(vm, 1));
                define_all(vm, o, props)
            }),
            ("entries", 1, |vm, a| list(vm, a, IterKind::Entries)),
            ("keys", 1, |vm, a| list(vm, a, IterKind::Keys)),
            ("values", 1, |vm, a| list(vm, a, IterKind::Values)),
            ("freeze", 1, |vm, a| restrict(vm, a, true, true)),
            ("seal", 1, |vm, a| restrict(vm, a, true, false)),
            ("preventExtensions", 1, |vm, a| restrict(vm, a, false, false)),
            ("isFrozen", 1, |vm, a| test_restricted(vm, a, true)),
            ("isSealed", 1, |vm, a| test_restricted(vm, a, false)),
            ("isExtensible", 1, |vm, a| match a.get(vm, 0).as_object() {
                Some(o) => Ok(Value::bool(vm.is_extensible(o)?)),
                None => Ok(Value::FALSE),
            }),
            ("fromEntries", 1, from_entries),
            ("getOwnPropertyDescriptor", 2, |vm, a| {
                let (o, k) = (a.get(vm, 0), a.get(vm, 1));
                let o = vm.to_object(o)?;
                let k = vm.to_key(k)?;
                Ok(match vm.get_own(o, k)? {
                    Some(p) => vm.describe_prop(p),
                    None => Value::UNDEFINED,
                })
            }),
            ("getOwnPropertyDescriptors", 1, |vm, a| {
                let o = a.get(vm, 0);
                let o = vm.to_object(o)?;
                let out = vm.new_object();
                for k in vm.own_keys(o)? {
                    if let Some(p) = vm.get_own(o, k)? {
                        let d = vm.describe_prop(p);
                        vm.heap.define(out, k, d, attr::ALL);
                    }
                }
                Ok(Value::object(out))
            }),
            ("getOwnPropertyNames", 1, |vm, a| own_names(vm, a, false)),
            ("getOwnPropertySymbols", 1, |vm, a| own_names(vm, a, true)),
            ("getPrototypeOf", 1, |vm, a| {
                let v = a.get(vm, 0);
                let p = match v.as_object() {
                    Some(o) => vm.proto_of(o)?,
                    None if v.is_nullish() => Some(vm.to_object(v)?),
                    None => vm.primitive_proto(v),
                };
                Ok(p.map_or(Value::NULL, Value::object))
            }),
            ("setPrototypeOf", 2, |vm, a| {
                let (v, p) = (a.get(vm, 0), a.get(vm, 1));
                if !p.is_object() && !p.is_null() {
                    let t = vm.brief(p);
                    return vm.type_error(format!("Object prototype may only be an Object or null: {t}"));
                }
                match v.as_object() {
                    Some(o) => {
                        if !vm.set_proto_of(o, p.as_object())? {
                            return cannot_set_proto(vm, o);
                        }
                        Ok(v)
                    }
                    None if v.is_nullish() => vm.type_error("Object.setPrototypeOf called on null or undefined"),
                    None => Ok(v),
                }
            }),
            ("groupBy", 2, group_by),
            ("hasOwn", 2, |vm, a| {
                let (o, k) = (a.get(vm, 0), a.get(vm, 1));
                has_own(vm, o, k)
            }),
            ("is", 2, |vm, a| {
                let (x, y) = (a.get(vm, 0), a.get(vm, 1));
                Ok(Value::bool(vm.same_value(x, y)))
            }),
        ],
    );
    vm.methods(
        p,
        &[
            ("hasOwnProperty", 1, |vm, a| {
                let (o, k) = (a.this(vm), a.get(vm, 0));
                has_own(vm, o, k)
            }),
            ("isPrototypeOf", 1, |vm, a| {
                let me = a.this(vm);
                let mut cur = a.get(vm, 0).as_object();
                while let Some(o) = cur {
                    cur = vm.proto_of(o)?;
                    if cur.map(Value::object) == Some(me) {
                        return Ok(Value::TRUE);
                    }
                }
                Ok(Value::FALSE)
            }),
            ("propertyIsEnumerable", 1, |vm, a| {
                let (o, k) = (a.this(vm), a.get(vm, 0));
                let k = vm.to_key(k)?;
                let o = vm.to_object(o)?;
                Ok(Value::bool(vm.get_own(o, k)?.is_some_and(|p| p.attrs & attr::E != 0)))
            }),
            ("toLocaleString", 0, |vm, a| {
                let v = a.this(vm);
                vm.invoke(v, "toString", &[])
            }),
            ("toString", 0, to_string),
            ("valueOf", 0, |vm, a| {
                let v = a.this(vm);
                Ok(Value::object(vm.to_object(v)?))
            }),
        ],
    );
    vm.accessor(
        p,
        "__proto__",
        |vm, a| {
            let o = a.this(vm);
            let o = vm.to_object(o)?;
            Ok(vm.proto_of(o)?.map_or(Value::NULL, Value::object))
        },
        Some(|vm, a| {
            let v = a.get(vm, 0);
            if let (Some(o), true) = (a.this(vm).as_object(), v.is_object() || v.is_null()) {
                if !vm.set_proto_of(o, v.as_object())? {
                    return cannot_set_proto(vm, o);
                }
            }
            Ok(Value::UNDEFINED)
        }),
        attr::C,
    );
}

fn construct(vm: &mut Vm, a: Args) -> JsResult<Value> {
    if a.is_construct() && a.new_target() != a.callee(vm) {
        let p = vm.realm.object_proto;
        let p = vm.proto_from(a.new_target(), p)?;
        return Ok(Value::object(vm.heap.new_object(Some(p), Kind::Ordinary)));
    }
    let v = a.get(vm, 0);
    if v.is_nullish() {
        return Ok(Value::object(vm.new_object()));
    }
    Ok(Value::object(vm.to_object(v)?))
}

fn assign(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let target = a.get(vm, 0);
    let target = Value::object(vm.to_object(target)?);
    for i in 1..a.len() {
        let src = a.get(vm, i);
        if src.is_nullish() {
            continue;
        }
        let s = vm.to_object(src)?;
        for k in vm.own_keys(s)? {
            if vm.get_own(s, k)?.is_some_and(|p| p.attrs & attr::E != 0) {
                let v = vm.get(Value::object(s), k)?;
                vm.set(target, k, v)?;
            }
        }
    }
    Ok(target)
}

fn create(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let p = a.get(vm, 0);
    if !p.is_object() && !p.is_null() {
        let t = vm.brief(p);
        return vm.type_error(format!("Object prototype may only be an Object or null: {t}"));
    }
    let o = Value::object(vm.heap.new_object(p.as_object(), Kind::Ordinary));
    let props = a.get(vm, 1);
    if props.is_undefined() { Ok(o) } else { define_all(vm, o, props) }
}

fn define_property(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (o, k, d) = (a.get(vm, 0), a.get(vm, 1), a.get(vm, 2));
    let Some(id) = o.as_object() else { return vm.type_error("Object.defineProperty called on non-object") };
    let k = vm.to_key(k)?;
    let d = vm.to_descriptor(d)?;
    if !vm.define_own(id, k, d)? {
        return cannot_define(vm, id, k);
    }
    Ok(o)
}

fn cannot_define<T>(vm: &mut Vm, o: ObjId, k: PropKey) -> JsResult<T> {
    let name = vm.heap.key_to_string(k);
    if vm.heap.get_own(o, k).is_none() {
        return vm.type_error(format!("Cannot define property {name}, object is not extensible"));
    }
    vm.type_error(format!("Cannot redefine property: {name}"))
}

fn define_all(vm: &mut Vm, o: Value, props: Value) -> JsResult<Value> {
    let Some(id) = o.as_object() else { return vm.type_error("Object.defineProperties called on non-object") };
    let p = vm.to_object(props)?;
    let mut list = Vec::new();
    for k in vm.own_keys(p)? {
        if vm.get_own(p, k)?.is_some_and(|p| p.attrs & attr::E != 0) {
            let d = vm.get(Value::object(p), k)?;
            list.push((k, vm.to_descriptor(d)?));
        }
    }
    for (k, d) in list {
        if !vm.define_own(id, k, d)? {
            return cannot_define(vm, id, k);
        }
    }
    Ok(o)
}

fn list(vm: &mut Vm, a: Args, kind: IterKind) -> JsResult<Value> {
    let v = a.get(vm, 0);
    let o = vm.to_object(v)?;
    let keys = vm.enumerable_keys(o)?;
    let shape = vm.heap[o].shape;
    let mut out = Vec::with_capacity(keys.len());
    for k in keys {
        if kind == IterKind::Keys {
            out.push(vm.heap.key_to_value(k));
            continue;
        }
        // A getter may have removed what comes later.
        if vm.heap[o].shape != shape && !vm.get_own(o, k)?.is_some_and(|p| p.attrs & attr::E != 0) {
            continue;
        }
        let v = vm.get(Value::object(o), k)?;
        out.push(match kind {
            IterKind::Values => v,
            _ => {
                let k = vm.heap.key_to_value(k);
                vm.new_array(vec![k, v])
            }
        });
    }
    Ok(vm.new_array(out))
}

fn restrict(vm: &mut Vm, a: Args, seal: bool, freeze: bool) -> JsResult<Value> {
    let v = a.get(vm, 0);
    let Some(o) = v.as_object() else { return Ok(v) };
    if let Kind::Proxy(_) = vm.heap[o].kind {
        if !vm.prevent_extensions(o)? {
            return vm.type_error("'preventExtensions' on proxy: trap returned falsish");
        }
        if seal {
            for k in vm.own_keys(o)? {
                let Some(p) = vm.get_own(o, k)? else { continue };
                let mut d = Descriptor { configurable: Some(false), ..Default::default() };
                if freeze && p.attrs & attr::ACCESSOR == 0 {
                    d.writable = Some(false);
                }
                vm.define_own(o, k, d)?;
            }
        }
        return Ok(v);
    }
    if let (Kind::TypedArray(t), true) = (&vm.heap[o].kind, freeze) {
        if t.length > 0 {
            return vm.type_error("Cannot freeze array buffer views with elements");
        }
    }
    vm.heap.restrict(o, seal, freeze);
    Ok(v)
}

fn test_restricted(vm: &mut Vm, a: Args, frozen: bool) -> JsResult<Value> {
    let Some(o) = a.get(vm, 0).as_object() else { return Ok(Value::TRUE) };
    if vm.is_extensible(o)? {
        return Ok(Value::FALSE);
    }
    for k in vm.own_keys(o)? {
        if let Some(p) = vm.get_own(o, k)? {
            let writable = p.attrs & (attr::W | attr::ACCESSOR) == attr::W;
            if p.attrs & attr::C != 0
                && !matches!(k, PropKey::Name(n) if vm.heap.array_len(o).is_some() && n == NameKey::from_interned(names::LENGTH))
                || (frozen && writable)
            {
                return Ok(Value::FALSE);
            }
        }
    }
    Ok(Value::TRUE)
}

fn from_entries(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let src = a.get(vm, 0);
    let out = vm.new_object();
    vm.protect(Value::object(out));
    let at = vm.open_iter(src)?;
    while let Some(e) = vm.iter_next(at)? {
        let r = (|| {
            if !e.is_object() {
                let t = vm.brief(e);
                return vm.type_error(format!("Iterator value {t} is not an entry object"));
            }
            let k = vm.get(e, PropKey::Index(0))?;
            let v = vm.get(e, PropKey::Index(1))?;
            let k = vm.to_key(k)?;
            vm.create_data(out, k, v)
        })();
        if let Err(t) = r {
            return Err(vm.iter_abort(at, t));
        }
    }
    Ok(Value::object(out))
}

fn own_names(vm: &mut Vm, a: Args, symbols: bool) -> JsResult<Value> {
    let v = a.get(vm, 0);
    let o = vm.to_object(v)?;
    let keys = vm.own_keys(o)?;
    let is_symbol = |k: &PropKey| matches!(k, PropKey::Name(n) if n.is_symbol());
    let list = keys.into_iter().filter(|k| is_symbol(k) == symbols).map(|k| vm.heap.key_to_value(k)).collect();
    Ok(vm.new_array(list))
}

fn has_own(vm: &mut Vm, o: Value, k: Value) -> JsResult<Value> {
    if let Some(o) = o.as_object() {
        let k = vm.to_key(k)?;
        return Ok(Value::bool(vm.get_own(o, k)?.is_some()));
    }
    let o = vm.to_object(o)?;
    let k = vm.to_key(k)?;
    Ok(Value::bool(vm.get_own(o, k)?.is_some()))
}

fn group_by(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (src, f) = (a.get(vm, 0), a.get(vm, 1));
    let f = vm.expect_callable(f)?;
    let out = vm.heap.new_object(None, Kind::Ordinary);
    vm.protect(Value::object(out));
    let at = vm.open_iter(src)?;
    let item = vm.protect(Value::UNDEFINED);
    let mut i = 0;
    while let Some(v) = vm.iter_next(at)? {
        vm.set_protected(item, v);
        let r = vm.call_open(f, Value::UNDEFINED, &[v, Value::index(i)]).and_then(|k| vm.to_key(k));
        let k = match r {
            Ok(k) => k,
            Err(t) => return Err(vm.iter_abort(at, t)),
        };
        match vm.heap.get_own(out, k).and_then(|p| p.value.as_object()) {
            Some(list) => {
                if let Kind::Array(l) = &mut vm.heap[list].kind {
                    l.push(v);
                }
                vm.heap.charge(8);
            }
            None => {
                let list = vm.new_array(vec![v]);
                vm.heap.define(out, k, list, attr::ALL);
            }
        }
        i += 1;
    }
    Ok(Value::object(out))
}

/// `Object.prototype.toString`.
fn to_string(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let v = a.this(vm);
    if v.is_undefined() {
        return Ok(vm.str("[object Undefined]"));
    }
    if v.is_null() {
        return Ok(vm.str("[object Null]"));
    }
    let o = vm.to_object(v)?;
    if matches!(&vm.heap[o].kind, Kind::Proxy(p) if p.target.is_null()) {
        return vm.type_error("Cannot perform 'IsArray' on a proxy that has been revoked");
    }
    let builtin = match &vm.heap[o].kind {
        _ if super::array::is_array(vm, v) => "Array",
        Kind::Arguments(_) => "Arguments",
        Kind::Error => "Error",
        Kind::Date(_) => "Date",
        Kind::RegExp(_) => "RegExp",
        Kind::Primitive(p) if p.is_string() => "String",
        Kind::Primitive(p) if p.is_number() => "Number",
        Kind::Primitive(p) if p.is_bool() => "Boolean",
        _ if vm.heap[o].is_callable() => "Function",
        _ => "Object",
    };
    let tag = vm.get(v, sym::TO_STRING_TAG.into())?;
    match tag.as_string() {
        Some(t) => {
            let t = vm.heap.str_to_rust(t);
            Ok(vm.str(&format!("[object {t}]")))
        }
        None if builtin == "Object" => Ok(Value::string(names::OBJECT_OBJECT)),
        None => Ok(vm.str(&format!("[object {builtin}]"))),
    }
}

fn cannot_set_proto<T>(vm: &mut Vm, o: ObjId) -> JsResult<T> {
    vm.type_error(if o == vm.realm.object_proto {
        "Immutable prototype object 'Object.prototype' cannot have their prototype set"
    } else if vm.heap[o].has(flag::EXTENSIBLE) {
        "Cyclic __proto__ value"
    } else {
        "#<Object> is not extensible"
    })
}
