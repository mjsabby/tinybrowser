//! `ArrayBuffer`, `DataView` and the typed arrays.

use super::array::elem;
use super::collections::needs_new;
use super::*;
use crate::names::sym;

const MAX_BYTES: f64 = 2147483648.0;

pub(super) fn init(vm: &mut Vm) {
    buffer(vm);
    data_view(vm);

    let p = vm.realm.typed_array_proto;
    // The common superclass is not a global.
    let base = vm.native_fn(
        "TypedArray",
        0,
        |vm, _| vm.type_error("Abstract class TypedArray not directly constructable"),
        true,
    );
    vm.heap.define(base, names::PROTOTYPE.into(), Value::object(p), 0);
    vm.heap.define(p, names::CONSTRUCTOR.into(), Value::object(base), attr::HIDDEN);
    vm.methods(base, &[("from", 1, from), ("of", 0, |vm, a| {
        let items = a.collect(vm, 0);
        build(vm, a, items)
    })]);
    let shared = super::array::shared_methods();
    vm.methods(p, &shared);
    vm.methods(
        p,
        &[
            ("set", 1, set),
            ("subarray", 2, |vm, a| {
                let t = this_typed(vm, a)?;
                let (from, to) = range(vm, a, 0, t.length)?;
                let view = TypedArray {
                    offset: t.offset + from * t.ty.size() as u32,
                    length: to.saturating_sub(from),
                    ..t
                };
                Ok(new_view(vm, view))
            }),
            ("slice", 2, |vm, a| {
                let t = this_typed(vm, a)?;
                let (from, to) = range(vm, a, 0, t.length)?;
                let size = t.ty.size();
                let at = t.offset as usize + from as usize * size;
                let n = to.saturating_sub(from) as usize * size;
                let bytes = bytes_of(vm, t.buffer)[at..at + n].to_vec();
                Ok(from_bytes(vm, t.ty, bytes))
            }),
            ("fill", 1, |vm, a| {
                let t = this_typed(vm, a)?;
                let v = a.get(vm, 0);
                let v = convert(vm, t.ty, v)?;
                let (from, to) = range(vm, a, 1, t.length)?;
                let (raw, n) = vm.heap.encode(t.ty, v);
                if from < to {
                    let at = t.offset as usize;
                    let dst = &mut bytes_mut(vm, t.buffer)[at + from as usize * n..at + to as usize * n];
                    dst.chunks_exact_mut(n).for_each(|c| c.copy_from_slice(&raw[..n]));
                }
                Ok(a.this(vm))
            }),
            ("map", 1, |vm, a| {
                let t = this_typed(vm, a)?;
                let me = a.this(vm);
                let cb = vm.callback(a.get(vm, 0), a.get(vm, 1))?;
                let out = from_bytes(vm, t.ty, vec![0; t.length as usize * t.ty.size()]);
                vm.protect(out);
                let Some(dst) = typed(vm, out) else { return Ok(out) };
                for i in 0..t.length as usize {
                    let v = vm.heap.typed_get(&t, i).unwrap_or(Value::UNDEFINED);
                    let r = vm.run_callback(&cb, &[v, Value::index(i), me])?;
                    if r.is_number() && !t.ty.is_bigint() {
                        vm.heap.typed_put(&dst, i, r);
                    } else {
                        vm.typed_set(&dst, i, r)?;
                    }
                }
                Ok(out)
            }),
            ("filter", 1, |vm, a| {
                let t = this_typed(vm, a)?;
                let me = a.this(vm);
                let cb = vm.callback(a.get(vm, 0), a.get(vm, 1))?;
                let mut keep = Vec::new();
                for i in 0..t.length as usize {
                    let v = vm.heap.typed_get(&t, i).unwrap_or(Value::UNDEFINED);
                    let r = vm.run_callback(&cb, &[v, Value::index(i), me])?;
                    if vm.truthy(r) {
                        keep.push(i);
                    }
                }
                let size = t.ty.size();
                let src = &bytes_of(vm, t.buffer)[t.offset as usize..];
                let bytes = keep.iter().flat_map(|i| &src[i * size..(i + 1) * size]).copied().collect();
                Ok(from_bytes(vm, t.ty, bytes))
            }),
            ("sort", 1, |vm, a| {
                let f = super::array::comparator(vm, a)?;
                let t = this_typed(vm, a)?;
                sort(vm, t, f)?;
                Ok(a.this(vm))
            }),
            ("toSorted", 1, |vm, a| {
                let f = super::array::comparator(vm, a)?;
                let copy = copy_of_this(vm, a)?;
                vm.protect(copy);
                if let Some(t) = typed(vm, copy) {
                    sort(vm, t, f)?;
                }
                Ok(copy)
            }),
            ("toReversed", 0, |vm, a| {
                let copy = copy_of_this(vm, a)?;
                vm.invoke(copy, "reverse", &[])
            }),
            ("with", 2, |vm, a| {
                let copy = copy_of_this(vm, a)?;
                let Some(t) = typed(vm, copy) else { return Ok(copy) };
                let (i, v) = (a.get(vm, 0), a.get(vm, 1));
                let i = vm.to_integer(i)?;
                let v = convert(vm, t.ty, v)?;
                let at = if i < 0.0 { i + t.length as f64 } else { i };
                if at < 0.0 || at >= t.length as f64 {
                    return vm.range_error("Invalid typed array index");
                }
                vm.heap.typed_put(&t, at as usize, v);
                Ok(copy)
            }),
            ("copyWithin", 2, |vm, a| {
                let t = this_typed(vm, a)?;
                let len = t.length as f64;
                let args = [a.get(vm, 0), a.get(vm, 1), a.get(vm, 2)];
                let to = vm.relative_index(args[0], len, 0.0)? as usize;
                let from = vm.relative_index(args[1], len, 0.0)? as usize;
                let end = vm.relative_index(args[2], len, len)? as usize;
                let n = end.saturating_sub(from).min(t.length as usize - to);
                let (size, base) = (t.ty.size(), t.offset as usize);
                let at = |i: usize| base + i * size;
                bytes_mut(vm, t.buffer).copy_within(at(from)..at(from + n), at(to));
                Ok(a.this(vm))
            }),
        ],
    );
    alias(vm, p, "values", sym::ITERATOR.into());
    let ts = Value::object(vm.realm.array_to_string);
    vm.heap.define(p, names::TO_STRING.into(), ts, attr::HIDDEN);
    vm.accessor(p, "length", |vm, a| Ok(Value::uint(this_typed(vm, a)?.length)), None, attr::C);
    vm.accessor(p, "buffer", |vm, a| Ok(Value::object(this_typed(vm, a)?.buffer)), None, attr::C);
    vm.accessor(p, "byteOffset", |vm, a| Ok(Value::uint(this_typed(vm, a)?.offset)), None, attr::C);
    vm.accessor(
        p,
        "byteLength",
        |vm, a| {
            let t = this_typed(vm, a)?;
            Ok(Value::index(t.length as usize * t.ty.size()))
        },
        None,
        attr::C,
    );
    vm.accessor_key(
        p,
        sym::TO_STRING_TAG.into(),
        "[Symbol.toStringTag]",
        |vm, a| {
            let v = a.this(vm);
            Ok(match typed(vm, v) {
                Some(t) => vm.str(t.ty.name()),
                None => Value::UNDEFINED,
            })
        },
        None,
        attr::C,
    );

    macro_rules! ctors {
        ($($ty:ident),*) => {[$((ElemType::$ty, (|vm, a| construct(vm, a, ElemType::$ty)) as NativeFn)),*]};
    }
    for (ty, f) in ctors!(I8, U8, U8Clamped, I16, U16, I32, U32, F16, F32, F64, I64, U64) {
        let p = vm.realm.typed_protos[ty as usize];
        let c = vm.constructor(ty.name(), 3, f, p);
        vm.heap.set_proto(c, Some(base));
        constants(vm, c, &[("BYTES_PER_ELEMENT", ty.size() as f64)]);
        constants(vm, p, &[("BYTES_PER_ELEMENT", ty.size() as f64)]);
        if ty == ElemType::U8 {
            text_encodings(vm, c, p);
        }
    }
}

// ---- helpers ---------------------------------------------------------------

pub(crate) fn typed(vm: &Vm, v: Value) -> Option<TypedArray> {
    match vm.heap[v.as_object()?].kind {
        Kind::TypedArray(t) => Some(t),
        _ => None,
    }
}

fn this_typed(vm: &mut Vm, a: Args) -> JsResult<TypedArray> {
    let v = a.this(vm);
    match typed(vm, v) {
        Some(t) => Ok(t),
        None => vm.type_error("this is not a typed array."),
    }
}

pub(crate) fn bytes_of(vm: &Vm, buffer: ObjId) -> &[u8] {
    match &vm.heap[buffer].kind {
        Kind::ArrayBuffer(b) => b,
        _ => &[],
    }
}
pub(crate) fn bytes_mut(vm: &mut Vm, buffer: ObjId) -> &mut [u8] {
    match &mut vm.heap[buffer].kind {
        Kind::ArrayBuffer(b) => b,
        _ => &mut [],
    }
}

/// Start and end arguments at positions `i` and `i + 1`, clamped to `len`.
fn range(vm: &mut Vm, a: Args, i: usize, len: u32) -> JsResult<(u32, u32)> {
    let (from, to) = (a.get(vm, i), a.get(vm, i + 1));
    let from = vm.relative_index(from, len as f64, 0.0)?;
    let to = vm.relative_index(to, len as f64, len as f64)?;
    Ok((from as u32, to as u32))
}

fn convert(vm: &mut Vm, ty: ElemType, v: Value) -> JsResult<Value> {
    if ty.is_bigint() { Ok(Value::bigint(vm.to_bigint(v)?)) } else { Ok(Value::double(vm.to_num(v)?)) }
}

fn new_view(vm: &mut Vm, t: TypedArray) -> Value {
    let p = vm.realm.typed_protos[t.ty as usize];
    Value::object(vm.heap.new_object(Some(p), Kind::TypedArray(t)))
}

impl Vm {
    pub fn new_array_buffer(&mut self, bytes: Vec<u8>) -> ObjId {
        let p = self.realm.array_buffer_proto;
        self.heap.charge(bytes.len());
        self.heap.new_object(Some(p), Kind::ArrayBuffer(bytes))
    }
    /// A typed array over a new buffer holding `bytes`.
    pub fn new_typed_array(&mut self, ty: ElemType, bytes: Vec<u8>) -> Value {
        from_bytes(self, ty, bytes)
    }
    /// The bytes a typed array, DataView or ArrayBuffer refers to.
    pub fn buffer_source(&self, v: Value) -> Option<&[u8]> {
        let o = v.as_object()?;
        match &self.heap[o].kind {
            Kind::ArrayBuffer(b) => Some(b),
            Kind::TypedArray(t) | Kind::DataView(t) => {
                let at = t.offset as usize;
                bytes_of(self, t.buffer).get(at..at + t.length as usize * t.ty.size())
            }
            _ => None,
        }
    }
    /// Mutable access to the bytes of a typed array, DataView or ArrayBuffer.
    pub fn buffer_source_mut(&mut self, v: Value) -> Option<&mut [u8]> {
        let o = v.as_object()?;
        let t = match self.heap[o].kind {
            Kind::ArrayBuffer(_) => return Some(bytes_mut(self, o)),
            Kind::TypedArray(t) | Kind::DataView(t) => t,
            _ => return None,
        };
        let at = t.offset as usize;
        bytes_mut(self, t.buffer).get_mut(at..at + t.length as usize * t.ty.size())
    }
}

fn from_bytes(vm: &mut Vm, ty: ElemType, bytes: Vec<u8>) -> Value {
    let length = (bytes.len() / ty.size()) as u32;
    let buffer = vm.new_array_buffer(bytes);
    new_view(vm, TypedArray { buffer, offset: 0, length, ty })
}

fn copy_of_this(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let t = this_typed(vm, a)?;
    let at = t.offset as usize;
    let bytes = bytes_of(vm, t.buffer)[at..at + t.length as usize * t.ty.size()].to_vec();
    Ok(from_bytes(vm, t.ty, bytes))
}

/// Encodes script values as the elements of a typed array.
fn encode_all(vm: &mut Vm, ty: ElemType, items: &[Value]) -> JsResult<Vec<u8>> {
    let mut bytes = Vec::with_capacity(items.len() * ty.size());
    for &v in items {
        let v = if v.is_number() && !ty.is_bigint() { v } else { convert(vm, ty, v.or_undefined())? };
        let (raw, n) = vm.heap.encode(ty, v);
        bytes.extend_from_slice(&raw[..n]);
    }
    Ok(bytes)
}

fn check_size(vm: &mut Vm, length: f64, size: usize) -> JsResult<usize> {
    if length < 0.0 || length * size as f64 > MAX_BYTES {
        let t = crate::numconv::number_to_string(length);
        return vm.range_error(format!("Invalid typed array length: {t}"));
    }
    Ok(length as usize * size)
}

fn construct(vm: &mut Vm, a: Args, ty: ElemType) -> JsResult<Value> {
    let proto = needs_new(vm, a, ty.name(), vm.realm.typed_protos[ty as usize])?;
    let src = a.get(vm, 0);
    let size = ty.size();
    let make = |vm: &mut Vm, t: TypedArray| Ok(Value::object(vm.heap.new_object(Some(proto), Kind::TypedArray(t))));
    let Some(o) = src.as_object() else {
        let n = vm.to_integer(src)?;
        let bytes = check_size(vm, n, size)?;
        let buffer = vm.new_array_buffer(vec![0; bytes]);
        return make(vm, TypedArray { buffer, offset: 0, length: n as u32, ty });
    };
    if let Kind::ArrayBuffer(b) = &vm.heap[o].kind {
        let total = b.len();
        let (offset, length) = (a.get(vm, 1), a.get(vm, 2));
        let offset = vm.to_integer(offset)?;
        if offset < 0.0 || offset % size as f64 != 0.0 {
            return vm.range_error(format!("start offset of {} should be a multiple of {size}", ty.name()));
        }
        let length = if length.is_undefined() {
            let rest = total as f64 - offset;
            if rest % size as f64 != 0.0 {
                return vm.range_error(format!("byte length of {} should be a multiple of {size}", ty.name()));
            }
            rest / size as f64
        } else {
            vm.to_integer(length)?
        };
        if length < 0.0 || offset + length * size as f64 > total as f64 {
            let t = crate::numconv::number_to_string(if length < 0.0 { offset } else { length });
            return vm.range_error(format!("Invalid typed array length: {t}"));
        }
        return make(vm, TypedArray { buffer: o, offset: offset as u32, length: length as u32, ty });
    }
    let bytes = if let Kind::TypedArray(s) = vm.heap[o].kind {
        if s.ty.is_bigint() != ty.is_bigint() {
            return vm.type_error("Cannot mix BigInt and other types, use explicit conversions");
        }
        check_size(vm, s.length as f64, size)?;
        let at = s.offset as usize;
        let raw = &bytes_of(vm, s.buffer)[at..at + s.length as usize * s.ty.size()];
        if s.ty == ty { raw.to_vec() } else { recode(vm, s, ty) }
    } else {
        let items = items_of(vm, src)?;
        check_size(vm, items.len() as f64, size)?;
        encode_all(vm, ty, &items)?
    };
    let length = (bytes.len() / size) as u32;
    let buffer = vm.new_array_buffer(bytes);
    make(vm, TypedArray { buffer, offset: 0, length, ty })
}

/// Elements of `s` converted to another element type.
fn recode(vm: &mut Vm, s: TypedArray, ty: ElemType) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.length as usize * ty.size());
    for i in 0..s.length as usize {
        let v = vm.heap.typed_get(&s, i).unwrap_or(Value::ZERO);
        let (raw, n) = vm.heap.encode(ty, v);
        out.extend_from_slice(&raw[..n]);
    }
    out
}

/// Elements of an iterable or array-like.
fn items_of(vm: &mut Vm, src: Value) -> JsResult<Vec<Value>> {
    let f = vm.get(src, sym::ITERATOR.into())?;
    if f.is_nullish() { vm.list_from_array_like(src) } else { vm.iterate_to_vec(src) }
}

/// Finishes `from` / `of` for the constructor `this`.
fn build(vm: &mut Vm, a: Args, items: Vec<Value>) -> JsResult<Value> {
    let c = a.this(vm);
    if !vm.is_constructor(c) {
        let t = vm.brief(c);
        return vm.type_error(format!("{t} is not a constructor"));
    }
    let list = vm.new_array(items);
    vm.construct(c, &[list], c)
}

fn from(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (src, f, this) = (a.get(vm, 0), a.get(vm, 1), a.get(vm, 2));
    let mut items = items_of(vm, src)?;
    if !f.is_undefined() {
        let cb = vm.callback(f, this)?;
        let list = vm.new_array(items);
        vm.protect(list);
        let Some(o) = list.as_object() else { return Ok(list) };
        for i in 0..vm.heap.array_len(o).unwrap_or(0) {
            let v = elem(vm, o, i as usize)?;
            let v = vm.run_callback(&cb, &[v, Value::uint(i)])?;
            vm.heap.define(o, PropKey::Index(i), v, attr::ALL);
        }
        items = vm.list_from_array_like(list)?;
    }
    build(vm, a, items)
}

fn set(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let t = this_typed(vm, a)?;
    let (src, offset) = (a.get(vm, 0), a.get(vm, 1));
    let offset = vm.to_integer(offset)?;
    if offset < 0.0 {
        return vm.range_error("offset is out of bounds");
    }
    let bytes = match typed(vm, src) {
        Some(s) if s.ty.is_bigint() != t.ty.is_bigint() => {
            return vm.type_error("Cannot mix BigInt and other types, use explicit conversions");
        }
        Some(s) if s.ty == t.ty => {
            let at = s.offset as usize;
            bytes_of(vm, s.buffer)[at..at + s.length as usize * s.ty.size()].to_vec()
        }
        Some(s) => recode(vm, s, t.ty),
        None => {
            let items = vm.list_from_array_like(src)?;
            encode_all(vm, t.ty, &items)?
        }
    };
    let at = offset * t.ty.size() as f64;
    if at + bytes.len() as f64 > (t.length as usize * t.ty.size()) as f64 {
        return vm.range_error("offset is out of bounds");
    }
    let at = t.offset as usize + at as usize;
    bytes_mut(vm, t.buffer)[at..at + bytes.len()].copy_from_slice(&bytes);
    Ok(Value::UNDEFINED)
}

fn sort(vm: &mut Vm, t: TypedArray, f: Option<crate::vm::Callback>) -> JsResult<()> {
    let n = t.length as usize;
    let mut items = Vec::with_capacity(n);
    for i in 0..n {
        items.push(vm.heap.typed_get(&t, i).unwrap_or(Value::ZERO));
    }
    let items = match f {
        Some(_) => super::array::sort_values(vm, items, f)?,
        None if t.ty.is_bigint() => {
            let heap = &vm.heap;
            items.sort_by(|a, b| match (a.as_bigint(), b.as_bigint()) {
                (Some(a), Some(b)) => heap[a].cmp(&heap[b]),
                _ => std::cmp::Ordering::Equal,
            });
            items
        }
        None => {
            // -0 sorts before 0 and NaN goes last.
            let mut nums: Vec<f64> = items.iter().map(|v| v.as_num()).collect();
            nums.sort_unstable_by(f64::total_cmp);
            nums.into_iter().map(Value::double).collect()
        }
    };
    for (i, v) in items.into_iter().enumerate() {
        vm.heap.typed_put(&t, i, v);
    }
    Ok(())
}

// ---- ArrayBuffer -----------------------------------------------------------

fn this_buffer(vm: &mut Vm, a: Args) -> JsResult<ObjId> {
    match a.this(vm).as_object().filter(|&o| matches!(vm.heap[o].kind, Kind::ArrayBuffer(_))) {
        Some(o) => Ok(o),
        None => vm.type_error("ArrayBuffer.prototype method called on incompatible receiver"),
    }
}

fn buffer(vm: &mut Vm) {
    let p = vm.realm.array_buffer_proto;
    let c = vm.constructor(
        "ArrayBuffer",
        1,
        |vm, a| {
            let p = needs_new(vm, a, "ArrayBuffer", vm.realm.array_buffer_proto)?;
            let n = a.get(vm, 0);
            let n = vm.to_integer(n)?;
            if !(0.0..=MAX_BYTES).contains(&n) {
                return vm.range_error("Array buffer allocation failed");
            }
            vm.heap.charge(n as usize);
            Ok(Value::object(vm.heap.new_object(Some(p), Kind::ArrayBuffer(vec![0; n as usize]))))
        },
        p,
    );
    vm.methods(
        c,
        &[("isView", 1, |vm, a| {
            let v = a.get(vm, 0).as_object();
            Ok(Value::bool(v.is_some_and(|o| matches!(vm.heap[o].kind, Kind::TypedArray(_) | Kind::DataView(_)))))
        })],
    );
    vm.methods(
        p,
        &[
            ("slice", 2, |vm, a| {
                let o = this_buffer(vm, a)?;
                let (from, to) = range(vm, a, 0, bytes_of(vm, o).len() as u32)?;
                let bytes = bytes_of(vm, o)[from as usize..to.max(from) as usize].to_vec();
                Ok(Value::object(vm.new_array_buffer(bytes)))
            }),
            ("transfer", 0, |vm, a| {
                let o = this_buffer(vm, a)?;
                if vm.heap[o].has(flag::DETACHED) {
                    return vm.type_error("Cannot perform ArrayBuffer.prototype.transfer on a detached ArrayBuffer");
                }
                let n = a.get(vm, 0);
                let n = if n.is_undefined() { bytes_of(vm, o).len() as f64 } else { vm.to_integer(n)? };
                if !(0.0..=MAX_BYTES).contains(&n) {
                    return vm.range_error("Array buffer allocation failed");
                }
                let mut bytes = match &mut vm.heap[o].kind {
                    Kind::ArrayBuffer(b) => std::mem::take(b),
                    _ => Vec::new(),
                };
                vm.heap[o].flags |= flag::DETACHED;
                bytes.resize(n as usize, 0);
                Ok(Value::object(vm.new_array_buffer(bytes)))
            }),
        ],
    );
    vm.accessor(
        p,
        "byteLength",
        |vm, a| {
            let o = this_buffer(vm, a)?;
            Ok(Value::index(bytes_of(vm, o).len()))
        },
        None,
        attr::C,
    );
    vm.accessor(
        p,
        "detached",
        |vm, a| {
            let o = this_buffer(vm, a)?;
            Ok(Value::bool(vm.heap[o].has(flag::DETACHED)))
        },
        None,
        attr::C,
    );
    vm.tag(p, "ArrayBuffer");
}

// ---- DataView --------------------------------------------------------------

fn this_view(vm: &mut Vm, a: Args) -> JsResult<TypedArray> {
    match a.this(vm).as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::DataView(t)) => Ok(*t),
        _ => vm.type_error("DataView.prototype method called on incompatible receiver"),
    }
}

/// Position of an access of `size` bytes at the offset in argument 0.
fn view_position(vm: &mut Vm, a: Args, size: usize) -> JsResult<(ObjId, usize)> {
    let t = this_view(vm, a)?;
    let at = a.get(vm, 0);
    let at = vm.to_integer(at)?;
    if at < 0.0 || at + size as f64 > t.length as f64 {
        return vm.range_error("Offset is outside the bounds of the DataView");
    }
    Ok((t.buffer, t.offset as usize + at as usize))
}

fn view_get(vm: &mut Vm, a: Args, ty: ElemType) -> JsResult<Value> {
    let (buffer, at) = view_position(vm, a, ty.size())?;
    let little = vm.truthy(a.get(vm, 1));
    if let Some(v) = vm.heap.decode(ty, bytes_of(vm, buffer), at, little) {
        return Ok(v);
    }
    // 64-bit integers: normalise the byte order, then decode as an element.
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&bytes_of(vm, buffer)[at..at + 8]);
    let u = if little { u64::from_le_bytes(raw) } else { u64::from_be_bytes(raw) };
    let b = if ty == ElemType::I64 {
        crate::bigint::BigInt::from_i64(u as i64)
    } else {
        crate::bigint::BigInt::from_u64(u)
    };
    Ok(vm.heap.new_bigint(b))
}

fn view_set(vm: &mut Vm, a: Args, ty: ElemType) -> JsResult<Value> {
    let v = a.get(vm, 1);
    let v = convert(vm, ty, v)?;
    let (buffer, at) = view_position(vm, a, ty.size())?;
    let little = vm.truthy(a.get(vm, 2));
    let (mut raw, n) = vm.heap.encode(ty, v);
    if !little {
        raw[..n].reverse();
    }
    bytes_mut(vm, buffer)[at..at + n].copy_from_slice(&raw[..n]);
    Ok(Value::UNDEFINED)
}

fn data_view(vm: &mut Vm) {
    let p = vm.realm.data_view_proto;
    vm.constructor(
        "DataView",
        1,
        |vm, a| {
            let p = needs_new(vm, a, "DataView", vm.realm.data_view_proto)?;
            let Some(buffer) = a.get(vm, 0).as_object().filter(|&o| matches!(vm.heap[o].kind, Kind::ArrayBuffer(_)))
            else {
                return vm.type_error("First argument to DataView constructor must be an ArrayBuffer");
            };
            let total = bytes_of(vm, buffer).len() as f64;
            let (offset, length) = (a.get(vm, 1), a.get(vm, 2));
            let offset = vm.to_integer(offset)?;
            if offset < 0.0 || offset > total {
                return vm.range_error("Start offset is outside the bounds of the buffer");
            }
            let length = if length.is_undefined() { total - offset } else { vm.to_integer(length)? };
            if length < 0.0 || offset + length > total {
                return vm.range_error("Invalid DataView length");
            }
            let t = TypedArray { buffer, offset: offset as u32, length: length as u32, ty: ElemType::U8 };
            Ok(Value::object(vm.heap.new_object(Some(p), Kind::DataView(t))))
        },
        p,
    );
    macro_rules! accessors {
        ($($ty:ident $get:literal $set:literal),*) => {
            vm.methods(p, &[$(
                ($get, 1, |vm, a| view_get(vm, a, ElemType::$ty)),
                ($set, 2, |vm, a| view_set(vm, a, ElemType::$ty)),
            )*]);
        };
    }
    accessors!(I8 "getInt8" "setInt8", U8 "getUint8" "setUint8", I16 "getInt16" "setInt16",
        U16 "getUint16" "setUint16", I32 "getInt32" "setInt32", U32 "getUint32" "setUint32",
        F16 "getFloat16" "setFloat16", F32 "getFloat32" "setFloat32", F64 "getFloat64" "setFloat64",
        I64 "getBigInt64" "setBigInt64", U64 "getBigUint64" "setBigUint64");
    vm.accessor(p, "buffer", |vm, a| Ok(Value::object(this_view(vm, a)?.buffer)), None, attr::C);
    vm.accessor(p, "byteLength", |vm, a| Ok(Value::uint(this_view(vm, a)?.length)), None, attr::C);
    vm.accessor(p, "byteOffset", |vm, a| Ok(Value::uint(this_view(vm, a)?.offset)), None, attr::C);
    vm.tag(p, "DataView");
}

// ---- base64 and hex --------------------------------------------------------

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn to_base64(bytes: &[u8], url: bool, pad: bool) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let digit = |i: u32| match BASE64[(i & 63) as usize] {
        b'+' if url => '-',
        b'/' if url => '_',
        c => c as char,
    };
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..=c.len() as u32 {
            out.push(digit(n >> (18 - 6 * k)));
        }
        if pad {
            out.extend(std::iter::repeat_n('=', 3 - c.len()));
        }
    }
    out
}

/// Decodes base64, ignoring ASCII white space. Padding is optional.
pub fn from_base64(text: &str, url: bool) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits, mut digits, mut padding) = (0u32, 0, 0usize, 0);
    for c in text.bytes().filter(|c| !matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' if !url => 62,
            b'/' if !url => 63,
            b'-' if url => 62,
            b'_' if url => 63,
            b'=' => {
                padding += 1;
                continue;
            }
            _ => return None,
        };
        if padding > 0 {
            return None;
        }
        digits += 1;
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    if digits % 4 == 1 || (padding > 0 && (digits + padding) % 4 != 0) || padding > 2 { None } else { Some(out) }
}

fn text_encodings(vm: &mut Vm, ctor: ObjId, proto: ObjId) {
    fn this_bytes(vm: &mut Vm, a: Args) -> JsResult<Vec<u8>> {
        this_typed(vm, a)?;
        let v = a.this(vm);
        Ok(vm.buffer_source(v).unwrap_or_default().to_vec())
    }
    fn is_url(vm: &mut Vm, options: Value) -> JsResult<bool> {
        if options.is_undefined() {
            return Ok(false);
        }
        let v = vm.get_str(options, "alphabet")?;
        Ok(!v.is_undefined() && vm.to_text(v)? == "base64url")
    }
    vm.methods(
        proto,
        &[
            ("toBase64", 0, |vm, a| {
                let bytes = this_bytes(vm, a)?;
                let o = a.get(vm, 0);
                let url = is_url(vm, o)?;
                let omit = if o.is_undefined() { o } else { vm.get_str(o, "omitPadding")? };
                let pad = !vm.truthy(omit);
                Ok(vm.str(&to_base64(&bytes, url, pad)))
            }),
            ("toHex", 0, |vm, a| {
                let hex: String = this_bytes(vm, a)?.iter().map(|b| format!("{b:02x}")).collect();
                Ok(vm.str(&hex))
            }),
        ],
    );
    vm.methods(
        ctor,
        &[
            ("fromBase64", 1, |vm, a| {
                let (s, o) = (a.get(vm, 0), a.get(vm, 1));
                let text = vm.to_text(s)?;
                let url = is_url(vm, o)?;
                match from_base64(&text, url) {
                    Some(b) => Ok(from_bytes(vm, ElemType::U8, b)),
                    None => Err(vm.throw(ErrorType::Syntax, "Invalid base64 string")),
                }
            }),
            ("fromHex", 1, |vm, a| {
                let s = a.get(vm, 0);
                let text = vm.to_text(s)?;
                let digits: Option<Vec<u32>> = text.chars().map(|c| c.to_digit(16)).collect();
                match digits.filter(|d| d.len() % 2 == 0) {
                    Some(d) => {
                        let bytes = d.chunks(2).map(|p| (p[0] << 4 | p[1]) as u8).collect();
                        Ok(from_bytes(vm, ElemType::U8, bytes))
                    }
                    None => Err(vm.throw(ErrorType::Syntax, "Invalid hex string")),
                }
            }),
        ],
    );
}
