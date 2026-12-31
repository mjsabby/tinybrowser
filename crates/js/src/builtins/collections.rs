//! `Map`, `Set` and the weak collections.

use super::*;
use crate::names::sym;
use crate::ordered::OrderedMap;

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.map_proto;
    let c = vm.constructor("Map", 0, |vm, a| construct(vm, a, "Map"), p);
    vm.methods(c, &[("groupBy", 2, group_by)]);
    vm.methods(
        p,
        &[
            ("get", 1, |vm, a| {
                let k = a.get(vm, 0);
                let k = vm.map_key(k);
                let v = map(vm, a, "Map")?.get(k);
                Ok(v.unwrap_or(Value::UNDEFINED))
            }),
            ("set", 2, |vm, a| {
                let (k, v) = (a.get(vm, 0), a.get(vm, 1));
                let k = vm.map_key(k);
                if map(vm, a, "Map")?.insert(k, v) {
                    vm.heap.charge(32);
                }
                Ok(a.this(vm))
            }),
            ("has", 1, |vm, a| has(vm, a, "Map")),
            ("delete", 1, |vm, a| remove(vm, a, "Map")),
            ("clear", 0, |vm, a| {
                map(vm, a, "Map")?.clear();
                Ok(Value::UNDEFINED)
            }),
            ("forEach", 1, |vm, a| for_each(vm, a, "Map")),
            ("entries", 0, |vm, a| iterate(vm, a, "Map", IterKind::Entries)),
            ("keys", 0, |vm, a| iterate(vm, a, "Map", IterKind::Keys)),
            ("values", 0, |vm, a| iterate(vm, a, "Map", IterKind::Values)),
            ("getOrInsert", 2, |vm, a| {
                let (k, v) = (a.get(vm, 0), a.get(vm, 1));
                let k = vm.map_key(k);
                let m = map(vm, a, "Map")?;
                if let Some(v) = m.get(k) {
                    return Ok(v);
                }
                m.insert(k, v);
                Ok(v)
            }),
            ("getOrInsertComputed", 2, |vm, a| {
                map(vm, a, "Map")?;
                let (key, f) = (a.get(vm, 0), a.get(vm, 1));
                let f = vm.expect_callable(f)?;
                let k = vm.map_key(key);
                if let Some(v) = map(vm, a, "Map")?.get(k) {
                    return Ok(v);
                }
                let arg = vm.unmap_key(k);
                let v = vm.call(f, Value::UNDEFINED, &[arg])?;
                map(vm, a, "Map")?.insert(k, v);
                Ok(v)
            }),
        ],
    );
    vm.realm.map_entries = alias(vm, p, "entries", sym::ITERATOR.into());
    vm.accessor(p, "size", |vm, a| Ok(Value::index(map(vm, a, "Map")?.len())), None, attr::C);
    vm.tag(p, "Map");

    let p = vm.realm.set_proto;
    vm.constructor("Set", 0, |vm, a| construct(vm, a, "Set"), p);
    vm.methods(
        p,
        &[
            ("add", 1, |vm, a| {
                let k = a.get(vm, 0);
                let k = vm.map_key(k);
                if map(vm, a, "Set")?.insert(k, k) {
                    vm.heap.charge(24);
                }
                Ok(a.this(vm))
            }),
            ("has", 1, |vm, a| has(vm, a, "Set")),
            ("delete", 1, |vm, a| remove(vm, a, "Set")),
            ("clear", 0, |vm, a| {
                map(vm, a, "Set")?.clear();
                Ok(Value::UNDEFINED)
            }),
            ("forEach", 1, |vm, a| for_each(vm, a, "Set")),
            ("entries", 0, |vm, a| iterate(vm, a, "Set", IterKind::Entries)),
            ("values", 0, |vm, a| iterate(vm, a, "Set", IterKind::Values)),
            ("union", 1, |vm, a| combine(vm, a, SetOp::Union)),
            ("intersection", 1, |vm, a| combine(vm, a, SetOp::Intersection)),
            ("difference", 1, |vm, a| combine(vm, a, SetOp::Difference)),
            ("symmetricDifference", 1, |vm, a| combine(vm, a, SetOp::Symmetric)),
            ("isSubsetOf", 1, is_subset),
            ("isDisjointFrom", 1, is_disjoint),
            ("isSupersetOf", 1, is_superset),
        ],
    );
    alias(vm, p, "values", names::KEYS.into());
    vm.realm.set_values = alias(vm, p, "values", sym::ITERATOR.into());
    vm.accessor(p, "size", |vm, a| Ok(Value::index(map(vm, a, "Set")?.len())), None, attr::C);
    vm.tag(p, "Set");

    let p = vm.realm.weak_map_proto;
    vm.constructor("WeakMap", 0, |vm, a| construct(vm, a, "WeakMap"), p);
    vm.methods(
        p,
        &[
            ("get", 1, |vm, a| {
                let k = a.get(vm, 0);
                Ok(map(vm, a, "WeakMap")?.get(k).unwrap_or(Value::UNDEFINED))
            }),
            ("set", 2, |vm, a| {
                let (k, v) = (weak_key(vm, a.get(vm, 0))?, a.get(vm, 1));
                map(vm, a, "WeakMap")?.insert(k, v);
                Ok(a.this(vm))
            }),
            ("getOrInsert", 2, |vm, a| {
                let (k, v) = (weak_key(vm, a.get(vm, 0))?, a.get(vm, 1));
                let m = map(vm, a, "WeakMap")?;
                if let Some(v) = m.get(k) {
                    return Ok(v);
                }
                m.insert(k, v);
                Ok(v)
            }),
            ("getOrInsertComputed", 2, |vm, a| {
                map(vm, a, "WeakMap")?;
                let (k, f) = (weak_key(vm, a.get(vm, 0))?, a.get(vm, 1));
                let f = vm.expect_callable(f)?;
                if let Some(v) = map(vm, a, "WeakMap")?.get(k) {
                    return Ok(v);
                }
                let v = vm.call(f, Value::UNDEFINED, &[k])?;
                map(vm, a, "WeakMap")?.insert(k, v);
                Ok(v)
            }),
            ("has", 1, |vm, a| has(vm, a, "WeakMap")),
            ("delete", 1, |vm, a| remove(vm, a, "WeakMap")),
        ],
    );
    vm.tag(p, "WeakMap");
    let p = vm.realm.weak_set_proto;
    vm.constructor("WeakSet", 0, |vm, a| construct(vm, a, "WeakSet"), p);
    vm.methods(
        p,
        &[
            ("add", 1, |vm, a| {
                let k = weak_key(vm, a.get(vm, 0))?;
                map(vm, a, "WeakSet")?.insert(k, k);
                Ok(a.this(vm))
            }),
            ("has", 1, |vm, a| has(vm, a, "WeakSet")),
            ("delete", 1, |vm, a| remove(vm, a, "WeakSet")),
        ],
    );
    vm.tag(p, "WeakSet");

    let p = vm.realm.weak_ref_proto;
    vm.constructor(
        "WeakRef",
        1,
        |vm, a| {
            let v = weak_key(vm, a.get(vm, 0))?;
            let p = needs_new(vm, a, "WeakRef", vm.realm.weak_ref_proto)?;
            Ok(Value::object(vm.heap.new_object(Some(p), Kind::WeakRef(v))))
        },
        p,
    );
    vm.methods(
        p,
        &[("deref", 0, |vm, a| match a.this(vm).as_object().map(|o| &vm.heap[o].kind) {
            Some(Kind::WeakRef(v)) => Ok(*v),
            _ => vm.type_error("not a WeakRef"),
        })],
    );
    vm.tag(p, "WeakRef");
    let p = vm.realm.finalization_proto;
    vm.constructor(
        "FinalizationRegistry",
        1,
        |vm, a| {
            let f = a.get(vm, 0);
            let f = vm.expect_callable(f)?;
            let p = needs_new(vm, a, "FinalizationRegistry", vm.realm.finalization_proto)?;
            Ok(Value::object(vm.heap.new_object(Some(p), Kind::FinalizationRegistry(Box::new((f, Vec::new()))))))
        },
        p,
    );
    vm.methods(
        p,
        &[
            ("register", 2, |vm, a| {
                let entry = WeakEntry { target: weak_key(vm, a.get(vm, 0))?, held: a.get(vm, 1), token: a.get(vm, 2) };
                if !entry.token.is_undefined() {
                    weak_key(vm, entry.token)?;
                }
                match a.this(vm).as_object().map(|o| &mut vm.heap[o].kind) {
                    Some(Kind::FinalizationRegistry(r)) => r.1.push(entry),
                    _ => return vm.type_error("not a FinalizationRegistry"),
                }
                Ok(Value::UNDEFINED)
            }),
            ("unregister", 1, |vm, a| {
                let token = weak_key(vm, a.get(vm, 0))?;
                match a.this(vm).as_object().map(|o| &mut vm.heap[o].kind) {
                    Some(Kind::FinalizationRegistry(r)) => {
                        let before = r.1.len();
                        r.1.retain(|e| e.token != token);
                        Ok(Value::bool(r.1.len() < before))
                    }
                    _ => vm.type_error("not a FinalizationRegistry"),
                }
            }),
        ],
    );
    vm.tag(p, "FinalizationRegistry");
}

/// The prototype for a new instance; plain calls are an error.
pub(super) fn needs_new(vm: &mut Vm, a: Args, class: &str, proto: ObjId) -> JsResult<ObjId> {
    if !a.is_construct() {
        return vm.type_error(format!("Constructor {class} requires 'new'"));
    }
    vm.proto_from(a.new_target(), proto)
}

fn weak_key(vm: &mut Vm, v: Value) -> JsResult<Value> {
    let ok = v.is_object() || v.as_symbol().is_some_and(|s| !vm.heap[s].registered);
    if ok {
        return Ok(v);
    }
    vm.type_error("Invalid value used as weak map key")
}

fn table<'a>(vm: &'a mut Vm, v: Value, class: &str) -> Option<&'a mut OrderedMap> {
    match (&mut vm.heap[v.as_object()?].kind, class) {
        (Kind::Map(m), "Map")
        | (Kind::Set(m), "Set")
        | (Kind::WeakMap(m), "WeakMap")
        | (Kind::WeakSet(m), "WeakSet") => Some(m),
        _ => None,
    }
}

/// The table behind `this`.
fn map<'a>(vm: &'a mut Vm, a: Args, class: &str) -> JsResult<&'a mut OrderedMap> {
    let this = a.this(vm);
    if table(vm, this, class).is_none() {
        let t = vm.brief(this);
        return vm.type_error(format!("Method {class}.prototype method called on incompatible receiver {t}"));
    }
    Ok(table(vm, this, class).expect("just checked"))
}

fn construct(vm: &mut Vm, a: Args, class: &'static str) -> JsResult<Value> {
    let r = &vm.realm;
    let (proto, keyed) = match class {
        "Map" => (r.map_proto, true),
        "Set" => (r.set_proto, false),
        "WeakMap" => (r.weak_map_proto, true),
        _ => (r.weak_set_proto, false),
    };
    let proto = needs_new(vm, a, class, proto)?;
    let data = Box::new(OrderedMap::new(keyed));
    let kind = match class {
        "Map" => Kind::Map(data),
        "Set" => Kind::Set(data),
        "WeakMap" => Kind::WeakMap(data),
        _ => Kind::WeakSet(data),
    };
    let me = Value::object(vm.heap.new_object(Some(proto), kind));
    let src = a.get(vm, 0);
    if src.is_nullish() {
        return Ok(me);
    }
    vm.protect(me);
    let weak = class.starts_with("Weak");
    // Subclasses may override the method that adds entries.
    let adder = if keyed { names::SET } else { names::ADD };
    let mut custom = vm.get(me, adder.into())?;
    vm.expect_callable(custom)?;
    if matches!(custom.as_object().map(|o| &vm.heap[o].kind), Some(Kind::Native(_))) {
        custom = Value::UNDEFINED;
    }
    let at = vm.open_iter(src)?;
    while let Some(e) = vm.iter_next(at)? {
        let r = (|| {
            let (k, v) = if keyed {
                if !e.is_object() {
                    let t = vm.brief(e);
                    return vm.type_error(format!("Iterator value {t} is not an entry object"));
                }
                (vm.get(e, PropKey::Index(0))?, vm.get(e, PropKey::Index(1))?)
            } else {
                (e, e)
            };
            if !custom.is_undefined() {
                vm.call(custom, me, &[k, v][..1 + keyed as usize])?;
                return Ok(());
            }
            let k = if weak { weak_key(vm, k)? } else { vm.map_key(k) };
            if let Some(t) = table(vm, me, class) {
                t.insert(k, v);
                vm.heap.charge(32);
            }
            Ok(())
        })();
        if let Err(t) = r {
            return Err(vm.iter_abort(at, t));
        }
        vm.tick()?;
    }
    Ok(me)
}

fn has(vm: &mut Vm, a: Args, class: &str) -> JsResult<Value> {
    let k = a.get(vm, 0);
    let k = vm.map_key(k);
    Ok(Value::bool(map(vm, a, class)?.contains(k)))
}

fn remove(vm: &mut Vm, a: Args, class: &str) -> JsResult<Value> {
    let k = a.get(vm, 0);
    let k = vm.map_key(k);
    Ok(Value::bool(map(vm, a, class)?.remove(k)))
}

fn iterate(vm: &mut Vm, a: Args, class: &str, kind: IterKind) -> JsResult<Value> {
    map(vm, a, class)?;
    match a.this(vm).as_object() {
        Some(o) => Ok(vm.map_iterator(o, kind)),
        None => Ok(Value::UNDEFINED),
    }
}

fn for_each(vm: &mut Vm, a: Args, class: &str) -> JsResult<Value> {
    let me = a.this(vm);
    let cursor = map(vm, a, class)?.cursor();
    let cb = vm.callback(a.get(vm, 0), a.get(vm, 1))?;
    while let Some((k, v)) = table(vm, me, class).and_then(|t| t.advance(&cursor)) {
        let k = vm.unmap_key(k);
        let v = if class == "Set" { k } else { v };
        vm.run_callback(&cb, &[v, k, me])?;
    }
    Ok(Value::UNDEFINED)
}

fn group_by(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (src, f) = (a.get(vm, 0), a.get(vm, 1));
    let f = vm.callback(f, Value::UNDEFINED)?;
    let p = vm.realm.map_proto;
    let out = Value::object(vm.heap.new_object(Some(p), Kind::Map(Box::new(OrderedMap::new(true)))));
    vm.protect(out);
    let at = vm.open_iter(src)?;
    let item = vm.protect(Value::UNDEFINED);
    let mut i = 0;
    while let Some(v) = vm.iter_next(at)? {
        vm.set_protected(item, v);
        let k = match vm.run_callback(&f, &[v, Value::index(i)]) {
            Ok(k) => vm.map_key(k),
            Err(t) => return Err(vm.iter_abort(at, t)),
        };
        match table(vm, out, "Map").and_then(|t| t.get(k)) {
            Some(list) => vm.append(list, v),
            None => {
                let list = vm.new_array(vec![v]);
                if let Some(t) = table(vm, out, "Map") {
                    t.insert(k, list);
                }
            }
        }
        i += 1;
    }
    Ok(out)
}

// ---- set algebra -----------------------------------------------------------

/// The argument of the set methods: anything with `size`, `has` and `keys`.
struct SetRecord {
    object: Value,
    size: f64,
    has: Value,
    keys: Value,
    /// A genuine set, whose contents can be read directly.
    native: bool,
}

impl SetRecord {
    fn new(vm: &mut Vm, a: Args) -> JsResult<SetRecord> {
        map(vm, a, "Set")?;
        let object = a.get(vm, 0);
        if !object.is_object() {
            let t = vm.brief(object);
            return vm.type_error(format!("{t} is not an object"));
        }
        let size = vm.get(object, names::SIZE.into())?;
        let size = vm.to_num(size)?;
        if size.is_nan() {
            return vm.type_error("The 'size' property must be a number");
        }
        if size < 0.0 {
            return vm.range_error("'size' must not be negative");
        }
        let has = vm.get(object, names::HAS.into())?;
        let has = vm.expect_callable(has)?;
        let keys = vm.get(object, names::KEYS.into())?;
        let keys = vm.expect_callable(keys)?;
        let native = keys == Value::object(vm.realm.set_values) && table(vm, object, "Set").is_some();
        Ok(SetRecord { object, size: size.trunc(), has, keys, native })
    }
    fn contains(&self, vm: &mut Vm, k: Value) -> JsResult<bool> {
        if self.native {
            return Ok(table(vm, self.object, "Set").is_some_and(|t| t.contains(k)));
        }
        let k = vm.unmap_key(k);
        let r = vm.call(self.has, self.object, &[k])?;
        Ok(vm.truthy(r))
    }
    /// Goes through the keys until `f` returns true. Returns whether it has.
    fn any_key(&self, vm: &mut Vm, mut f: impl FnMut(&mut Vm, Value) -> JsResult<bool>) -> JsResult<bool> {
        if self.native {
            let Some(cursor) = table(vm, self.object, "Set").map(|t| t.cursor()) else { return Ok(false) };
            while let Some((k, _)) = table(vm, self.object, "Set").and_then(|t| t.advance(&cursor)) {
                if f(vm, k)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let it = vm.call(self.keys, self.object, &[])?;
        if !it.is_object() {
            return vm.type_error("Result of the keys method is not an object");
        }
        let next = vm.get(it, names::NEXT.into())?;
        loop {
            vm.tick()?;
            let r = vm.call(next, it, &[])?;
            if !r.is_object() {
                return vm.type_error("Iterator result is not an object");
            }
            let done = vm.get(r, names::DONE.into())?;
            if vm.truthy(done) {
                return Ok(false);
            }
            let k = vm.get(r, names::VALUE.into())?;
            let k = vm.map_key(k);
            if f(vm, k)? {
                let end = vm.get(it, names::RETURN.into())?;
                if !end.is_nullish() && !vm.call(end, it, &[])?.is_object() {
                    return vm.type_error("Iterator result is not an object");
                }
                return Ok(true);
            }
        }
    }
}

/// Goes through the set behind `this` until `f` returns true, also through what is added
/// meanwhile. Returns whether it has.
fn any_own(vm: &mut Vm, a: Args, mut f: impl FnMut(&mut Vm, Value) -> JsResult<bool>) -> JsResult<bool> {
    let cursor = map(vm, a, "Set")?.cursor();
    while let Some((k, _)) = map(vm, a, "Set")?.advance(&cursor) {
        if f(vm, k)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(PartialEq)]
enum SetOp {
    Union,
    Intersection,
    Difference,
    Symmetric,
}

fn combine(vm: &mut Vm, a: Args, op: SetOp) -> JsResult<Value> {
    let other = SetRecord::new(vm, a)?;
    let own = map(vm, a, "Set")?;
    let is_small = own.len() as f64 <= other.size;
    let mut out = OrderedMap::new(false);
    if op != SetOp::Intersection {
        for (k, _) in own.iter() {
            out.insert(k, k);
        }
    }
    match op {
        SetOp::Intersection | SetOp::Difference if is_small => {
            any_own(vm, a, |vm, k| {
                match (other.contains(vm, k)?, &op) {
                    (true, SetOp::Intersection) => out.insert(k, k),
                    (true, _) => out.remove(k),
                    _ => false,
                };
                Ok(false)
            })?;
        }
        _ => {
            other.any_key(vm, |vm, k| {
                let is_own = map(vm, a, "Set")?.contains(k);
                match op {
                    SetOp::Union => out.insert(k, k),
                    SetOp::Intersection => is_own && out.insert(k, k),
                    SetOp::Difference => out.remove(k),
                    SetOp::Symmetric if is_own => out.remove(k),
                    SetOp::Symmetric => out.insert(k, k),
                };
                Ok(false)
            })?;
        }
    }
    let p = vm.realm.set_proto;
    vm.heap.charge(out.byte_size());
    Ok(Value::object(vm.heap.new_object(Some(p), Kind::Set(Box::new(out)))))
}

fn is_disjoint(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let other = SetRecord::new(vm, a)?;
    let shares = if map(vm, a, "Set")?.len() as f64 <= other.size {
        any_own(vm, a, |vm, k| other.contains(vm, k))?
    } else {
        other.any_key(vm, |vm, k| Ok(map(vm, a, "Set")?.contains(k)))?
    };
    Ok(Value::bool(!shares))
}

fn is_subset(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let other = SetRecord::new(vm, a)?;
    let fits = map(vm, a, "Set")?.len() as f64 <= other.size;
    Ok(Value::bool(fits && !any_own(vm, a, |vm, k| Ok(!other.contains(vm, k)?))?))
}

fn is_superset(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let other = SetRecord::new(vm, a)?;
    let fits = map(vm, a, "Set")?.len() as f64 >= other.size;
    Ok(Value::bool(fits && !other.any_key(vm, |vm, k| Ok(!map(vm, a, "Set")?.contains(k)))?))
}
