//! `Array`. Many methods are generic over array-likes and shared with typed arrays.

use super::*;
use crate::bytecode::Op;
use crate::names::sym;
use crate::vm::Callback;
use std::cmp::Ordering;

/// Largest length arrays can have.
const MAX_LENGTH: f64 = 4294967295.0;
/// Largest length array-likes can have.
const MAX_SAFE: f64 = 9007199254740991.0;

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.array_proto;
    let c = vm.constructor("Array", 1, construct, p);
    vm.realm.array_ctor = c;
    vm.methods(
        c,
        &[
            ("isArray", 1, |vm, a| Ok(Value::bool(is_array(vm, a.get(vm, 0))))),
            ("of", 0, |vm, a| {
                let items = a.collect(vm, 0);
                build(vm, a, items, true)
            }),
            ("from", 1, from),
            ("fromAsync", 1, from_async),
        ],
    );
    let shared = shared_methods();
    vm.methods(p, &shared);
    vm.methods(
        p,
        &[
            ("concat", 1, concat),
            ("copyWithin", 2, copy_within),
            ("fill", 1, fill),
            ("filter", 1, filter),
            ("flat", 0, |vm, a| {
                let depth = a.get(vm, 0);
                let depth = if depth.is_undefined() { 1.0 } else { vm.to_integer(depth)? };
                let o = this_object(vm, a)?;
                let mut out = Vec::new();
                flatten(vm, o, depth, &mut out)?;
                Ok(vm.new_array(out))
            }),
            ("flatMap", 1, flat_map),
            ("map", 1, map),
            ("pop", 0, pop),
            ("push", 1, push),
            ("shift", 0, shift),
            ("slice", 2, slice),
            ("sort", 1, sort),
            ("splice", 2, splice),
            ("toReversed", 0, |vm, a| {
                let mut v = this_items(vm, a)?;
                v.reverse();
                Ok(vm.new_array(v))
            }),
            ("toSorted", 1, |vm, a| {
                let f = comparator(vm, a)?;
                let v = this_items(vm, a)?;
                let v = sort_values(vm, v, f)?;
                Ok(vm.new_array(v))
            }),
            ("toSpliced", 2, |vm, a| {
                let mut v = this_items(vm, a)?;
                let (start, count) = splice_range(vm, a, v.len() as f64)?;
                v.splice(start as usize..(start + count) as usize, a.collect(vm, 2));
                Ok(vm.new_array(v))
            }),
            ("unshift", 1, unshift),
            ("with", 2, |vm, a| {
                let mut v = this_items(vm, a)?;
                let i = a.get(vm, 0);
                let i = vm.to_integer(i)?;
                let at = if i < 0.0 { i + v.len() as f64 } else { i };
                if at < 0.0 || at >= v.len() as f64 {
                    return vm.range_error("Invalid index : ".to_owned() + &crate::numconv::number_to_string(i));
                }
                v[at as usize] = a.get(vm, 1);
                Ok(vm.new_array(v))
            }),
        ],
    );
    let to_string = vm.native("toString", 0, |vm, a| {
        let v = a.this(vm);
        let o = Value::object(vm.to_object(v)?);
        let f = vm.get(o, names::JOIN.into())?;
        if vm.is_callable(f) {
            return vm.call(f, o, &[]);
        }
        let k = vm.heap.key("toString");
        let f = vm.get(Value::object(vm.realm.object_proto), k)?;
        vm.call(f, o, &[])
    });
    vm.heap.define(p, names::TO_STRING.into(), Value::object(to_string), attr::HIDDEN);
    vm.realm.array_to_string = to_string;
    vm.realm.array_values = alias(vm, p, "values", sym::ITERATOR.into());
    vm.heap[p].flags |= flag::IS_PROTO;
}

/// Methods that work the same on arrays and typed arrays.
pub(super) fn shared_methods() -> Vec<(&'static str, u8, NativeFn)> {
    vec![
        ("at", 1, |vm, a| {
            let o = this_object(vm, a)?;
            let len = vm.length_of(Value::object(o))?;
            let i = a.get(vm, 0);
            let i = vm.to_integer(i)?;
            let i = if i < 0.0 { i + len } else { i };
            if i < 0.0 || i >= len { Ok(Value::UNDEFINED) } else { elem(vm, o, i as usize) }
        }),
        ("entries", 0, |vm, a| iterator(vm, a, IterKind::Entries)),
        ("keys", 0, |vm, a| iterator(vm, a, IterKind::Keys)),
        ("values", 0, |vm, a| iterator(vm, a, IterKind::Values)),
        ("every", 1, |vm, a| {
            let hit = search(vm, a, false, true, false)?;
            Ok(Value::bool(hit.is_none()))
        }),
        ("some", 1, |vm, a| {
            let hit = search(vm, a, false, true, true)?;
            Ok(Value::bool(hit.is_some()))
        }),
        ("find", 1, |vm, a| Ok(search(vm, a, false, false, true)?.map_or(Value::UNDEFINED, |h| h.1))),
        ("findIndex", 1, |vm, a| Ok(search(vm, a, false, false, true)?.map_or(Value::int(-1), |h| h.0))),
        ("findLast", 1, |vm, a| Ok(search(vm, a, true, false, true)?.map_or(Value::UNDEFINED, |h| h.1))),
        ("findLastIndex", 1, |vm, a| Ok(search(vm, a, true, false, true)?.map_or(Value::int(-1), |h| h.0))),
        ("forEach", 1, for_each),
        ("includes", 1, |vm, a| {
            let o = this_object(vm, a)?;
            let (len, from) = search_start(vm, a, o)?;
            let want = a.get(vm, 0);
            for i in from..len {
                let v = elem(vm, o, i)?;
                if vm.same_value_zero(v, want) {
                    return Ok(Value::TRUE);
                }
            }
            Ok(Value::FALSE)
        }),
        ("indexOf", 1, |vm, a| {
            let o = this_object(vm, a)?;
            let (len, from) = search_start(vm, a, o)?;
            let want = a.get(vm, 0);
            for i in from..len {
                if let Some(v) = elem_if_present(vm, o, i)? {
                    if vm.strict_eq(v, want) {
                        return Ok(Value::index(i));
                    }
                }
            }
            Ok(Value::int(-1))
        }),
        ("lastIndexOf", 1, |vm, a| {
            let o = this_object(vm, a)?;
            let len = vm.length_of(Value::object(o))?;
            if len == 0.0 {
                return Ok(Value::int(-1));
            }
            let want = a.get(vm, 0);
            let from = if a.len() > 1 {
                let i = a.get(vm, 1);
                let i = vm.to_integer(i)?;
                if i < 0.0 { len + i } else { i.min(len - 1.0) }
            } else {
                len - 1.0
            };
            let mut i = from;
            while i >= 0.0 {
                if let Some(v) = elem_if_present(vm, o, i as usize)? {
                    if vm.strict_eq(v, want) {
                        return Ok(Value::num(i));
                    }
                }
                i -= 1.0;
            }
            Ok(Value::int(-1))
        }),
        ("join", 1, |vm, a| {
            let sep = a.get(vm, 0);
            let sep = if sep.is_undefined() { names::COMMA } else { vm.to_str(sep)? };
            join(vm, a, sep, false)
        }),
        ("toLocaleString", 0, |vm, a| join(vm, a, names::COMMA, true)),
        ("reduce", 1, |vm, a| reduce(vm, a, false)),
        ("reduceRight", 1, |vm, a| reduce(vm, a, true)),
        ("reverse", 0, reverse),
    ]
}

pub(super) fn is_array(vm: &Vm, v: Value) -> bool {
    match v.as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::Array(_) | Kind::SparseArray(_)) => true,
        Some(Kind::Proxy(p)) => is_array(vm, p.target),
        _ => false,
    }
}

/// `this` converted to an object that stays reachable during the call.
pub(super) fn this_object(vm: &mut Vm, a: Args) -> JsResult<ObjId> {
    let v = a.this(vm);
    if let Some(o) = v.as_object() {
        if matches!(&vm.heap[o].kind, Kind::TypedArray(t) if vm.heap[t.buffer].has(flag::DETACHED)) {
            return vm.type_error("Cannot perform the operation on a detached ArrayBuffer");
        }
        return Ok(o);
    }
    let o = vm.to_object(v)?;
    vm.protect(Value::object(o));
    Ok(o)
}

fn index_key(vm: &mut Vm, i: usize) -> JsResult<PropKey> {
    if i < u32::MAX as usize { Ok(PropKey::Index(i as u32)) } else { vm.to_key(Value::num(i as f64)) }
}

/// The element at `i`, or `None` if there is none (a hole).
#[inline]
pub(super) fn elem_if_present(vm: &mut Vm, o: ObjId, i: usize) -> JsResult<Option<Value>> {
    match &vm.heap[o].kind {
        Kind::Array(v) | Kind::Arguments(v) => {
            if let Some(v) = v.get(i).filter(|v| !v.is_hole()) {
                return Ok(Some(*v));
            }
        }
        Kind::TypedArray(t) => {
            let t = *t;
            return Ok(vm.heap.typed_get(&t, i));
        }
        _ => {}
    }
    let k = index_key(vm, i)?;
    if vm.has_property(o, k)? { Ok(Some(vm.get(Value::object(o), k)?)) } else { Ok(None) }
}
#[inline]
pub(super) fn elem(vm: &mut Vm, o: ObjId, i: usize) -> JsResult<Value> {
    Ok(elem_if_present(vm, o, i)?.unwrap_or(Value::UNDEFINED))
}

fn set_elem(vm: &mut Vm, o: ObjId, i: usize, v: Value) -> JsResult<()> {
    let k = index_key(vm, i)?;
    vm.set(Value::object(o), k, v)
}

/// All elements, holes read as undefined.
fn this_items(vm: &mut Vm, a: Args) -> JsResult<Vec<Value>> {
    let o = this_object(vm, a)?;
    let len = checked_len(vm, o)?;
    items(vm, o, len)
}

/// The first `len` elements of an array-like, holes read as undefined.
fn items(vm: &mut Vm, o: ObjId, len: usize) -> JsResult<Vec<Value>> {
    if let Kind::Array(v) = &vm.heap[o].kind {
        if v.len() == len && !v.iter().any(|v| v.is_hole()) {
            return Ok(v.clone());
        }
    }
    let mut out = Vec::with_capacity(len.min(1 << 16));
    for i in 0..len {
        out.push(elem(vm, o, i)?);
        vm.heap.charge(8);
        vm.tick()?;
    }
    Ok(out)
}

/// Moves an element to another position, or a hole.
fn move_elem(vm: &mut Vm, o: ObjId, from: f64, to: f64) -> JsResult<()> {
    let k = index_key(vm, to as usize)?;
    vm.tick()?;
    match elem_if_present(vm, o, from as usize)? {
        Some(v) => vm.set(Value::object(o), k, v),
        None => vm.delete(Value::object(o), k),
    }
}

fn delete_elem(vm: &mut Vm, o: ObjId, i: f64) -> JsResult<()> {
    let k = index_key(vm, i as usize)?;
    vm.delete(Value::object(o), k)
}

fn set_len(vm: &mut Vm, o: ObjId, len: f64) -> JsResult<()> {
    if len > MAX_SAFE {
        return vm.type_error("Pushing elements past 2 ** 53 - 1 is not possible");
    }
    vm.set(Value::object(o), names::LENGTH.into(), Value::num(len))
}

fn checked_len(vm: &mut Vm, o: ObjId) -> JsResult<usize> {
    let len = vm.length_of(Value::object(o))?;
    if len > MAX_LENGTH {
        return vm.range_error("Invalid array length");
    }
    Ok(len as usize)
}

/// Whether element stores can bypass `set`.
fn is_plain_array(vm: &Vm, o: ObjId) -> bool {
    matches!(vm.heap[o].kind, Kind::Array(_))
        && vm.heap[o].flags & (flag::FROZEN | flag::EXTENSIBLE | flag::SEALED) == flag::EXTENSIBLE
}

fn construct(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let proto = vm.realm.array_proto;
    let proto = vm.proto_from(a.new_target(), proto)?;
    let first = a.get(vm, 0);
    if a.len() == 1 && first.is_number() {
        let n = first.as_num();
        if n < 0.0 || n.fract() != 0.0 || n > MAX_LENGTH {
            return vm.range_error("Invalid array length");
        }
        let o = vm.heap.new_object(Some(proto), Kind::Array(Vec::new()));
        vm.heap.charge(n as usize);
        vm.heap.set_array_len(o, n as u32);
        return Ok(Value::object(o));
    }
    let items = a.collect(vm, 0);
    vm.heap.charge(items.len() * 8);
    Ok(Value::object(vm.heap.new_object(Some(proto), Kind::Array(items))))
}

/// Finishes `Array.from` and `Array.of`, which create an instance of whatever
/// constructor they are called on.
fn build(vm: &mut Vm, a: Args, items: Vec<Value>, pass_len: bool) -> JsResult<Value> {
    let c = a.this(vm);
    if c == Value::object(vm.realm.array_ctor) || !vm.is_constructor(c) {
        return Ok(vm.new_array(items));
    }
    let len = Value::index(items.len());
    let list = vm.new_array(items);
    vm.protect(list);
    let out = vm.construct(c, if pass_len { std::slice::from_ref(&len) } else { &[] }, c)?;
    vm.protect(out);
    let (Some(o), Some(l)) = (out.as_object(), list.as_object()) else { return Ok(out) };
    for i in 0..len.as_num() as usize {
        let v = elem(vm, l, i)?;
        vm.create_data(o, PropKey::Index(i as u32), v)?;
    }
    vm.set(out, names::LENGTH.into(), len)?;
    Ok(out)
}

fn from(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (src, f, this) = (a.get(vm, 0), a.get(vm, 1), a.get(vm, 2));
    let cb = if f.is_undefined() { None } else { Some(vm.callback(f, this)?) };
    if src.is_nullish() {
        let t = vm.brief(src);
        return vm.type_error(format!("{t} is not iterable"));
    }
    let method = vm.get(src, sym::ITERATOR.into())?;
    let out = vm.new_array(Vec::new());
    vm.protect(out);
    if method.is_nullish() {
        let o = vm.to_object(src)?;
        let len = checked_len(vm, o)?;
        vm.protect(Value::object(o));
        for i in 0..len {
            let mut v = elem(vm, o, i)?;
            if let Some(cb) = &cb {
                v = vm.run_callback(cb, &[v, Value::index(i)])?;
            }
            vm.append(out, v);
            vm.tick()?;
        }
        let list = vm.array_items_of(out);
        return build(vm, a, list, true);
    }
    let Some(cb) = cb else {
        let list = vm.iterate_to_vec(src)?;
        return build(vm, a, list, false);
    };
    let at = vm.open_iter(src)?;
    let mut i = 0;
    while let Some(v) = vm.iter_next(at)? {
        match vm.run_callback(&cb, &[v, Value::index(i)]) {
            Ok(v) => vm.append(out, v),
            Err(t) => return Err(vm.iter_abort(at, t)),
        }
        i += 1;
        vm.tick()?;
    }
    let list = vm.array_items_of(out);
    build(vm, a, list, false)
}

fn from_async(vm: &mut Vm, a: Args) -> JsResult<Value> {
    // Easiest to express in the language itself.
    const SOURCE: &str = "(async (src, f, self) => {
        const out = [];
        let i = 0;
        const it = src[Symbol.asyncIterator] || src[Symbol.iterator] ? src : Array.from(src);
        for await (const v of it) out.push(f ? await f.call(self, v, i++) : v);
        return out;
    })";
    let f = vm.eval("Array.fromAsync", SOURCE)?;
    vm.protect(f);
    let list = [a.get(vm, 0), a.get(vm, 1), a.get(vm, 2)];
    vm.call_open(f, Value::UNDEFINED, &list)
}

impl Vm {
    /// Takes the elements out of an array the caller created.
    fn array_items_of(&mut self, arr: Value) -> Vec<Value> {
        match arr.as_object().map(|o| &mut self.heap[o].kind) {
            Some(Kind::Array(v)) => std::mem::take(v),
            _ => Vec::new(),
        }
    }

    /// Appends to an array the caller created.
    #[inline]
    pub(crate) fn append(&mut self, arr: Value, v: Value) {
        if let Some(Kind::Array(a)) = arr.as_object().map(|o| &mut self.heap[o].kind) {
            a.push(v);
            self.heap.charge(8);
        }
    }
}

fn iterator(vm: &mut Vm, a: Args, kind: IterKind) -> JsResult<Value> {
    let target = Value::object(this_object(vm, a)?);
    let p = vm.realm.array_iterator_proto;
    let state = IterState::Array { target, index: 0, kind };
    Ok(Value::object(vm.heap.new_object(Some(p), Kind::Iter(Box::new(state)))))
}

/// Finds the first element whose callback result is `want`.
fn search(vm: &mut Vm, a: Args, back: bool, skip_holes: bool, want: bool) -> JsResult<Option<(Value, Value)>> {
    let want = if skip_holes { want } else { true };
    let o = this_object(vm, a)?;
    let len = vm.length_of(Value::object(o))? as usize;
    let cb = vm.callback(a.get(vm, 0), a.get(vm, 1))?;
    let slot = vm.protect(Value::UNDEFINED);
    for k in 0..len {
        let i = if back { len - 1 - k } else { k };
        let v = match elem_if_present(vm, o, i)? {
            Some(v) => v,
            None if skip_holes => continue,
            None => Value::UNDEFINED,
        };
        vm.set_protected(slot, v);
        let r = vm.run_callback(&cb, &[v, Value::index(i), Value::object(o)])?;
        if vm.truthy(r) == want {
            return Ok(Some((Value::index(i), v)));
        }
    }
    Ok(None)
}

fn for_each(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let len = vm.length_of(Value::object(o))? as usize;
    let cb = vm.callback(a.get(vm, 0), a.get(vm, 1))?;
    for i in 0..len {
        if let Some(v) = elem_if_present(vm, o, i)? {
            vm.run_callback(&cb, &[v, Value::index(i), Value::object(o)])?;
        }
    }
    Ok(Value::UNDEFINED)
}

fn map(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let len = checked_len(vm, o)?;
    let cb = vm.callback(a.get(vm, 0), a.get(vm, 1))?;
    let out = vm.new_array(Vec::with_capacity(len.min(1 << 24)));
    vm.protect(out);
    for i in 0..len {
        let v = match elem_if_present(vm, o, i)? {
            Some(v) => vm.run_callback(&cb, &[v, Value::index(i), Value::object(o)])?,
            None => Value::HOLE,
        };
        vm.append(out, v);
        vm.tick()?;
    }
    Ok(out)
}

fn filter(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let len = checked_len(vm, o)?;
    let cb = vm.callback(a.get(vm, 0), a.get(vm, 1))?;
    let out = vm.new_array(Vec::new());
    vm.protect(out);
    let slot = vm.protect(Value::UNDEFINED);
    for i in 0..len {
        if let Some(v) = elem_if_present(vm, o, i)? {
            vm.set_protected(slot, v);
            let r = vm.run_callback(&cb, &[v, Value::index(i), Value::object(o)])?;
            if vm.truthy(r) {
                vm.append(out, v);
            }
        }
    }
    Ok(out)
}

fn flat_map(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let len = checked_len(vm, o)?;
    let cb = vm.callback(a.get(vm, 0), a.get(vm, 1))?;
    let out = vm.new_array(Vec::new());
    vm.protect(out);
    for i in 0..len {
        let Some(v) = elem_if_present(vm, o, i)? else { continue };
        let r = vm.run_callback(&cb, &[v, Value::index(i), Value::object(o)])?;
        match r.as_object().filter(|_| is_array(vm, r)) {
            Some(inner) => {
                let mut list = Vec::new();
                flatten(vm, inner, 0.0, &mut list)?;
                for v in list {
                    vm.append(out, v);
                }
            }
            None => vm.append(out, r),
        }
    }
    Ok(out)
}

fn flatten(vm: &mut Vm, o: ObjId, depth: f64, out: &mut Vec<Value>) -> JsResult<()> {
    // Where it is in each of the arrays around the current one.
    let mut open = vec![(o, 0, checked_len(vm, o)?)];
    while let Some((o, i, len)) = open.last_mut() {
        if *i >= *len {
            open.pop();
            continue;
        }
        let (o, at) = (*o, *i);
        *i += 1;
        vm.tick()?;
        let Some(v) = elem_if_present(vm, o, at)? else { continue };
        match v.as_object().filter(|_| depth >= open.len() as f64 && is_array(vm, v)) {
            Some(inner) => {
                // One that contains itself has no end.
                if out.len() > 100_000_000 || open.len() > 1_000_000 {
                    return vm.range_error("Maximum call stack size exceeded");
                }
                let len = checked_len(vm, inner)?;
                open.push((inner, 0, len));
            }
            None => out.push(v),
        }
    }
    Ok(())
}

fn reduce(vm: &mut Vm, a: Args, right: bool) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let len = vm.length_of(Value::object(o))? as usize;
    let cb = vm.callback(a.get(vm, 0), Value::UNDEFINED)?;
    let mut k = 0;
    let at = |k: usize| if right { len - 1 - k } else { k };
    let mut acc = a.get(vm, 1);
    if a.len() < 2 {
        loop {
            if k >= len {
                return vm.type_error("Reduce of empty array with no initial value");
            }
            k += 1;
            if let Some(v) = elem_if_present(vm, o, at(k - 1))? {
                acc = v;
                break;
            }
        }
    }
    while k < len {
        let i = at(k);
        k += 1;
        if let Some(v) = elem_if_present(vm, o, i)? {
            acc = vm.run_callback(&cb, &[acc, v, Value::index(i), Value::object(o)])?;
        }
    }
    Ok(acc)
}

fn search_start(vm: &mut Vm, a: Args, o: ObjId) -> JsResult<(usize, usize)> {
    let len = vm.length_of(Value::object(o))?;
    if len == 0.0 {
        return Ok((0, 0));
    }
    let from = a.get(vm, 1);
    let from = vm.relative_index(from, len, 0.0)?;
    Ok((len as usize, from as usize))
}

fn join(vm: &mut Vm, a: Args, sep: StrId, locale: bool) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    if vm.join_stack.contains(&o) {
        return Ok(Value::string(names::EMPTY));
    }
    if vm.join_stack.len() > 100 {
        return vm.range_error("Maximum call stack size exceeded");
    }
    vm.join_stack.push(o);
    let r = join_items(vm, o, sep, locale, a);
    vm.join_stack.pop();
    r
}

fn join_items(vm: &mut Vm, o: ObjId, sep: StrId, locale: bool, a: Args) -> JsResult<Value> {
    let len = vm.length_of(Value::object(o))? as usize;
    let mut buf = StrBuf::new();
    vm.heap.flatten(sep);
    for i in 0..len {
        if i > 0 {
            buf.push_view(vm.heap[sep].view());
        }
        let v = elem(vm, o, i)?;
        if v.is_nullish() {
            continue;
        }
        let s = if locale {
            let list = [a.get(vm, 0), a.get(vm, 1)];
            let r = vm.invoke(v, "toLocaleString", &list)?;
            vm.to_str(r)?
        } else {
            vm.to_str(v)?
        };
        buf.push_view(vm.heap.view(s));
        if buf.len() > crate::string::MAX_LEN {
            return vm.range_error("Invalid string length");
        }
        vm.tick()?;
    }
    vm.heap.charge(buf.len());
    Ok(Value::string(vm.heap.str_from_buf(buf)))
}

fn concat(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let first = Value::object(this_object(vm, a)?);
    let mut out: Vec<Value> = Vec::new();
    for v in std::iter::once(first).chain(a.collect(vm, 0)) {
        let spread = match v.as_object() {
            None => false,
            Some(_) => {
                let s = vm.get(v, sym::IS_CONCAT_SPREADABLE.into())?;
                if s.is_undefined() { is_array(vm, v) } else { vm.truthy(s) }
            }
        };
        let Some(o) = v.as_object().filter(|_| spread) else {
            out.push(v);
            continue;
        };
        if let Kind::Array(items) = &vm.heap[o].kind {
            out.extend_from_slice(items);
            continue;
        }
        let len = checked_len(vm, o)?;
        for i in 0..len {
            let v = elem_if_present(vm, o, i)?.unwrap_or(Value::HOLE);
            out.push(v);
            vm.heap.charge(8);
            vm.tick()?;
        }
    }
    Ok(vm.new_array(out))
}

pub(super) fn copy_within(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let len = vm.length_of(Value::object(o))?;
    let args = [a.get(vm, 0), a.get(vm, 1), a.get(vm, 2)];
    let mut to = vm.relative_index(args[0], len, 0.0)?;
    let mut from = vm.relative_index(args[1], len, 0.0)?;
    let end = vm.relative_index(args[2], len, len)?;
    let mut count = (end - from).min(len - to);
    // Overlapping ranges are copied from the far end.
    let mut step = 1.0;
    if from < to && to < from + count {
        step = -1.0;
        from += count - 1.0;
        to += count - 1.0;
    }
    while count > 0.0 {
        move_elem(vm, o, from, to)?;
        from += step;
        to += step;
        count -= 1.0;
    }
    Ok(Value::object(o))
}

fn fill(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let len = vm.length_of(Value::object(o))?;
    let (v, from, to) = (a.get(vm, 0), a.get(vm, 1), a.get(vm, 2));
    let from = vm.relative_index(from, len, 0.0)? as usize;
    let to = vm.relative_index(to, len, len)? as usize;
    let plain = is_plain_array(vm, o);
    if let (Kind::Array(items), true) = (&mut vm.heap[o].kind, plain) {
        let to = to.min(items.len());
        if from < to {
            items[from..to].fill(v);
        }
        return Ok(Value::object(o));
    }
    for i in from..to {
        set_elem(vm, o, i, v)?;
    }
    Ok(Value::object(o))
}

fn pop(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let plain = is_plain_array(vm, o);
    if let (Kind::Array(items), true) = (&mut vm.heap[o].kind, plain) {
        match items.last().copied() {
            None => return Ok(Value::UNDEFINED),
            Some(v) if !v.is_hole() => {
                items.pop();
                return Ok(v);
            }
            _ => {}
        }
    }
    let me = Value::object(o);
    let len = vm.length_of(me)?;
    if len == 0.0 {
        vm.set(me, names::LENGTH.into(), Value::ZERO)?;
        return Ok(Value::UNDEFINED);
    }
    let v = elem(vm, o, len as usize - 1)?;
    let k = index_key(vm, len as usize - 1)?;
    vm.delete(me, k)?;
    vm.set(me, names::LENGTH.into(), Value::num(len - 1.0))?;
    Ok(v)
}

fn push(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    if is_plain_array(vm, o) {
        for i in 0..a.len() {
            let v = a.get(vm, i);
            if let Kind::Array(items) = &mut vm.heap[o].kind {
                items.push(v);
            }
        }
        vm.heap.charge(a.len() * 8);
        return Ok(Value::uint(vm.heap.array_len(o).unwrap_or(0)));
    }
    let len = vm.length_of(Value::object(o))?;
    if !vm.heap[o].has(flag::EXTENSIBLE) && !a.is_empty() {
        return vm.type_error(format!("Cannot add property {len}, object is not extensible"));
    }
    let new = len + a.len() as f64;
    if new > MAX_SAFE {
        return vm.type_error("Pushing elements past 2 ** 53 - 1 is not possible");
    }
    for i in 0..a.len() {
        let v = a.get(vm, i);
        set_elem(vm, o, len as usize + i, v)?;
    }
    set_len(vm, o, new)?;
    Ok(Value::num(new))
}

fn shift(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    if is_plain_array(vm, o) {
        if let Kind::Array(items) = &mut vm.heap[o].kind {
            if items.is_empty() {
                return Ok(Value::UNDEFINED);
            }
            return Ok(items.remove(0).or_undefined());
        }
    }
    let len = vm.length_of(Value::object(o))?;
    if len == 0.0 {
        set_len(vm, o, 0.0)?;
        return Ok(Value::UNDEFINED);
    }
    let first = elem(vm, o, 0)?;
    let mut k = 1.0;
    while k < len {
        move_elem(vm, o, k, k - 1.0)?;
        k += 1.0;
    }
    delete_elem(vm, o, len - 1.0)?;
    set_len(vm, o, len - 1.0)?;
    Ok(first)
}

fn unshift(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let new = a.collect(vm, 0);
    if is_plain_array(vm, o) {
        vm.heap.charge(new.len() * 8);
        if let Kind::Array(items) = &mut vm.heap[o].kind {
            items.splice(0..0, new);
            return Ok(Value::index(items.len()));
        }
    }
    let len = vm.length_of(Value::object(o))?;
    let n = new.len() as f64;
    if n > 0.0 {
        if len + n > MAX_SAFE {
            return vm.type_error("Pushing elements past 2 ** 53 - 1 is not possible");
        }
        let mut k = len;
        while k > 0.0 {
            k -= 1.0;
            move_elem(vm, o, k, k + n)?;
        }
        for (i, v) in new.into_iter().enumerate() {
            set_elem(vm, o, i, v)?;
        }
    }
    set_len(vm, o, len + n)?;
    Ok(Value::num(len + n))
}

fn reverse(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    if is_plain_array(vm, o) {
        if let Kind::Array(items) = &mut vm.heap[o].kind {
            items.reverse();
        }
        return Ok(Value::object(o));
    }
    let len = vm.length_of(Value::object(o))?;
    let (mut lo, mut hi) = (0.0, len - 1.0);
    while lo < hi {
        let a = elem_if_present(vm, o, lo as usize)?;
        let b = elem_if_present(vm, o, hi as usize)?;
        for (i, v, other) in [(lo, b, a), (hi, a, b)] {
            match v {
                Some(v) => set_elem(vm, o, i as usize, v)?,
                None if other.is_some() => delete_elem(vm, o, i)?,
                None => {}
            }
        }
        lo += 1.0;
        hi -= 1.0;
        vm.tick()?;
    }
    Ok(Value::object(o))
}

fn slice(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let len = vm.length_of(Value::object(o))?;
    let (from, to) = (a.get(vm, 0), a.get(vm, 1));
    let from = vm.relative_index(from, len, 0.0)? as usize;
    let to = (vm.relative_index(to, len, len)? as usize).max(from);
    if let Kind::Array(items) = &vm.heap[o].kind {
        let list = items[from.min(items.len())..to.min(items.len())].to_vec();
        return Ok(vm.new_array(list));
    }
    if to - from > u32::MAX as usize {
        return vm.range_error("Invalid array length");
    }
    let mut out = Vec::with_capacity((to - from).min(1 << 20));
    for i in from..to {
        out.push(elem_if_present(vm, o, i)?.unwrap_or(Value::HOLE));
        vm.tick()?;
    }
    Ok(vm.new_array(out))
}

fn splice_range(vm: &mut Vm, a: Args, len: f64) -> JsResult<(f64, f64)> {
    let start = a.get(vm, 0);
    let start = vm.relative_index(start, len, 0.0)?;
    let count = match a.len() {
        0 => 0.0,
        1 => len - start,
        _ => {
            let c = a.get(vm, 1);
            vm.to_integer(c)?.clamp(0.0, len - start)
        }
    };
    Ok((start, count))
}

fn splice(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let o = this_object(vm, a)?;
    let len = vm.length_of(Value::object(o))?;
    let (start, count) = splice_range(vm, a, len)?;
    let (from, to) = (start as usize, (start + count) as usize);
    let new = a.collect(vm, 2);
    vm.heap.charge(new.len() * 8);
    if is_plain_array(vm, o) {
        if let Kind::Array(items) = &mut vm.heap[o].kind {
            let removed = items.splice(from..to, new).collect();
            return Ok(vm.new_array(removed));
        }
    }
    let n = new.len() as f64;
    if len + n - count > MAX_SAFE {
        return vm.type_error("Pushing elements past 2 ** 53 - 1 is not possible");
    }
    if count > MAX_LENGTH {
        return vm.range_error("Invalid array length");
    }
    let mut removed = Vec::new();
    for i in from..to {
        removed.push(elem_if_present(vm, o, i)?.unwrap_or(Value::HOLE));
        vm.heap.charge(8);
        vm.tick()?;
    }
    if n < count {
        let mut k = start;
        while k < len - count {
            move_elem(vm, o, k + count, k + n)?;
            k += 1.0;
        }
        let mut k = len;
        while k > len - count + n {
            k -= 1.0;
            delete_elem(vm, o, k)?;
        }
    } else if n > count {
        let mut k = len - count;
        while k > start {
            k -= 1.0;
            move_elem(vm, o, k + count, k + n)?;
        }
    }
    for (i, v) in new.into_iter().enumerate() {
        set_elem(vm, o, from + i, v)?;
    }
    set_len(vm, o, len - count + n)?;
    Ok(vm.new_array(removed))
}

// ---- sorting ---------------------------------------------------------------

pub(super) fn comparator(vm: &mut Vm, a: Args) -> JsResult<Option<Callback>> {
    let f = a.get(vm, 0);
    if f.is_undefined() {
        return Ok(None);
    }
    if !vm.is_callable(f) {
        return vm.type_error("The comparison function must be either a function or undefined");
    }
    Ok(Some(vm.callback(f, Value::UNDEFINED)?))
}

fn sort(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let f = comparator(vm, a)?;
    let o = this_object(vm, a)?;
    let len = checked_len(vm, o)?;
    let mut items = Vec::with_capacity(len.min(1 << 24));
    for i in 0..len {
        if let Some(v) = elem_if_present(vm, o, i)? {
            items.push(v);
        }
        vm.tick()?;
    }
    let present = items.len();
    let mut items = sort_values(vm, items, f)?;
    // The comparison function may have tampered with the array.
    if is_plain_array(vm, o) && vm.heap.array_len(o) == Some(len as u32) {
        items.resize(len, Value::HOLE);
        if let Kind::Array(v) = &mut vm.heap[o].kind {
            *v = items;
        }
        return Ok(Value::object(o));
    }
    for (i, v) in items.into_iter().enumerate() {
        set_elem(vm, o, i, v)?;
    }
    for i in present..len {
        let k = index_key(vm, i)?;
        vm.delete(Value::object(o), k)?;
    }
    Ok(Value::object(o))
}

/// Sorts values by the comparison function, or as strings without one.
/// Undefined values go last.
pub(super) fn sort_values(vm: &mut Vm, mut items: Vec<Value>, f: Option<Callback>) -> JsResult<Vec<Value>> {
    let total = items.len();
    items.retain(|v| !v.is_undefined());
    let undefined = total - items.len();
    let mut out = match f {
        None => sort_as_strings(vm, items)?,
        Some(f) => match native_order(vm, &f, &items) {
            Some(sorted) => sorted,
            None => {
                let list = vm.new_array(items);
                vm.protect(list);
                merge_sort(vm, list, &f)?
            }
        },
    };
    out.extend(std::iter::repeat_n(Value::UNDEFINED, undefined));
    Ok(out)
}

fn sort_as_strings(vm: &mut Vm, items: Vec<Value>) -> JsResult<Vec<Value>> {
    let mut keyed = Vec::with_capacity(items.len());
    for v in items {
        let s = vm.to_str(v)?;
        vm.heap.flatten(s);
        keyed.push((s, v));
    }
    let heap = &vm.heap;
    keyed.sort_by(|a, b| heap[a.0].view().cmp(&heap[b.0].view()));
    Ok(keyed.into_iter().map(|k| k.1).collect())
}

/// Recognises `(a, b) => a - b`, `(a, b) => b.key - a.key` and the like, whose
/// result can be computed without calling the function.
fn native_order(vm: &mut Vm, f: &Callback, items: &[Value]) -> Option<Vec<Value>> {
    let func = &f.closure()?.func;
    if func.nparams != 2 || func.is_async || func.is_generator {
        return None;
    }
    let (key, descending) = match func.code[..] {
        [Op::Sub(d, a, b), Op::Return(r), ..] if d == r && a != b && a <= 2 && b <= 2 && a > 0 && b > 0 => {
            (None, a == 2)
        }
        [Op::GetProp(x, a, c), Op::GetProp(y, b, e), Op::Sub(d, p, q), Op::Return(r), ..]
            if (p, q, r) == (x, y, d) && x != y && a != b && a <= 2 && b <= 2 && a > 0 && b > 0 =>
        {
            let (c, e) = (func.caches[c as usize].key, func.caches[e as usize].key);
            if c != e {
                return None;
            }
            (Some(c), a == 2)
        }
        _ => return None,
    };
    let mut keyed = Vec::with_capacity(items.len());
    for &v in items {
        let k = match key {
            None => v,
            Some(k) => {
                let p = vm.heap.get_own(v.as_object()?, PropKey::Name(k))?;
                if p.attrs & attr::ACCESSOR != 0 {
                    return None;
                }
                p.value
            }
        };
        if !k.is_number() || k.as_num().is_nan() {
            return None;
        }
        keyed.push((k.as_num(), v));
    }
    let order = |a: &(f64, Value), b: &(f64, Value)| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal);
    if descending {
        keyed.sort_by(|a, b| order(b, a));
    } else {
        keyed.sort_by(order);
    }
    Some(keyed.into_iter().map(|k| k.1).collect())
}

/// Stable merge sort that tolerates inconsistent and throwing comparisons.
fn merge_sort(vm: &mut Vm, list: Value, f: &Callback) -> JsResult<Vec<Value>> {
    let Some(o) = list.as_object() else { return Ok(Vec::new()) };
    let n = vm.heap.array_len(o).unwrap_or(0) as usize;
    let mut idx: Vec<u32> = (0..n as u32).collect();
    let mut buf = idx.clone();
    let greater = |vm: &mut Vm, a: u32, b: u32| -> JsResult<bool> {
        let (x, y) = (elem(vm, o, a as usize)?, elem(vm, o, b as usize)?);
        let r = vm.run_callback(f, &[x, y])?;
        if r.is_int() {
            return Ok(r.as_int() > 0);
        }
        Ok(vm.to_num(r)? > 0.0)
    };
    const RUN: usize = 8;
    for start in (0..n).step_by(RUN) {
        for i in start + 1..(start + RUN).min(n) {
            let v = idx[i];
            let mut j = i;
            while j > start && greater(vm, idx[j - 1], v)? {
                idx[j] = idx[j - 1];
                j -= 1;
            }
            idx[j] = v;
        }
    }
    let mut width = RUN;
    while width < n {
        for start in (0..n).step_by(width * 2) {
            let mid = (start + width).min(n);
            let end = (start + width * 2).min(n);
            // Already in order: common for presorted data.
            if mid >= end || !greater(vm, idx[mid - 1], idx[mid])? {
                buf[start..end].copy_from_slice(&idx[start..end]);
                continue;
            }
            let (mut l, mut r) = (start, mid);
            for slot in buf[start..end].iter_mut() {
                let take_right = l >= mid || (r < end && greater(vm, idx[l], idx[r])?);
                *slot = if take_right { idx[r] } else { idx[l] };
                if take_right {
                    r += 1;
                } else {
                    l += 1;
                }
            }
        }
        std::mem::swap(&mut idx, &mut buf);
        width *= 2;
    }
    match &vm.heap[o].kind {
        Kind::Array(v) => Ok(idx.into_iter().map(|i| v[i as usize]).collect()),
        _ => Ok(Vec::new()),
    }
}
