//! The standard library.

mod array;
mod clone;
mod collections;
pub mod console;
pub mod date;
mod error;
mod function;
pub mod inspect;
pub mod intl;
mod iterator;
mod json;
mod math;
mod number;
mod object;
mod promise;
mod reflect;
mod regexp;
mod string;
mod symbol;
mod typed;
mod zones;

pub use clone::structured_clone;
pub(crate) use intl::Service as IntlService;
pub use json::{parse as parse_json, stringify as to_json};
pub use typed::{from_base64, to_base64};

use crate::names;
use crate::object::*;
use crate::shape::attr;
use crate::string::{StrBuf, StrView};
use crate::value::*;
use crate::vm::{ErrorType, Vm};

/// Builds the intrinsic objects and the global object.
pub(crate) fn init(vm: &mut Vm) {
    let object_proto = vm.heap.new_object(None, Kind::Ordinary);
    let noop: NativeFn = |_, _| Ok(Value::UNDEFINED);
    let native = Native { func: noop, name: names::EMPTY, len: 0, ctor: false };
    let function_proto = vm.heap.new_object(Some(object_proto), Kind::Native(native));
    vm.heap[function_proto].flags |= flag::LAZY_FN;
    let mut proto = |parent: ObjId| vm.heap.new_object(Some(parent), Kind::Ordinary);
    let iterator_proto = proto(object_proto);
    let async_iterator_proto = proto(object_proto);
    let error_proto = proto(object_proto);
    let mut error_protos = [error_proto; ErrorType::COUNT];
    for p in &mut error_protos[1..] {
        *p = proto(error_proto);
    }
    let typed_array_proto = proto(object_proto);
    let mut typed_protos = [typed_array_proto; 12];
    for p in &mut typed_protos {
        *p = proto(typed_array_proto);
    }
    let global = proto(object_proto);
    macro_rules! protos {
        ($($parent:ident: $($name:ident)*;)*) => { $($(let $name = proto($parent);)*)* };
    }
    protos! {
        object_proto: boolean_proto number_proto string_proto symbol_proto bigint_proto promise_proto
            regexp_proto date_proto map_proto set_proto weak_map_proto weak_set_proto weak_ref_proto
            finalization_proto array_buffer_proto data_view_proto;
        iterator_proto: array_iterator_proto map_iterator_proto set_iterator_proto string_iterator_proto
            regexp_iterator_proto helper_proto wrap_proto generator_proto;
        async_iterator_proto: async_generator_proto;
        function_proto: async_function_proto generator_function_proto async_generator_function_proto;
    }
    let array_proto = vm.heap.new_object(Some(object_proto), Kind::Array(Vec::new()));
    let r = &mut vm.realm;
    macro_rules! assign { ($($name:ident)*) => { $(r.$name = $name;)* }; }
    assign! {
        global object_proto function_proto array_proto string_proto number_proto boolean_proto symbol_proto
        bigint_proto iterator_proto async_iterator_proto array_iterator_proto map_iterator_proto
        set_iterator_proto string_iterator_proto regexp_iterator_proto helper_proto wrap_proto generator_proto
        async_generator_proto async_function_proto generator_function_proto async_generator_function_proto
        promise_proto regexp_proto date_proto map_proto set_proto weak_map_proto weak_set_proto weak_ref_proto
        finalization_proto array_buffer_proto data_view_proto typed_array_proto typed_protos error_protos
    }
    vm.object_shape = vm.heap.root_shape(Some(object_proto));
    vm.heap.protos = crate::heap::LazyProtos {
        object: Some(object_proto),
        generator: Some(generator_proto),
        async_generator: Some(async_generator_proto),
    };

    object::init(vm);
    function::init(vm);
    error::init(vm);
    symbol::init(vm);
    iterator::init(vm);
    array::init(vm);
    string::init(vm);
    number::init(vm);
    math::init(vm);
    collections::init(vm);
    typed::init(vm);
    regexp::init(vm);
    date::init(vm);
    json::init(vm);
    promise::init(vm);
    reflect::init(vm);
    intl::init(vm);
    console::init(vm);

    let g = vm.realm.global;
    vm.set_global("globalThis", Value::object(g));
    for (name, v) in [("undefined", Value::UNDEFINED), ("NaN", Value::NAN), ("Infinity", Value::double(f64::INFINITY))]
    {
        let key = vm.heap.key(name);
        vm.heap.define(g, key, v, 0);
    }
    vm.methods(
        g,
        &[
            ("encodeURIComponent", 1, |vm, a| encode(vm, a, b"-_.!~*'()")),
            ("encodeURI", 1, |vm, a| encode(vm, a, b"-_.!~*'();/?:@&=+$,#")),
            ("decodeURIComponent", 1, |vm, a| decode(vm, a, b"")),
            ("decodeURI", 1, |vm, a| decode(vm, a, b";/?:@&=+$,#")),
            ("queueMicrotask", 1, |vm, a| {
                let f = a.get(vm, 0);
                let f = vm.expect_callable(f)?;
                vm.enqueue_job(f, Value::UNDEFINED);
                Ok(Value::UNDEFINED)
            }),
            ("structuredClone", 1, |vm, a| {
                let v = a.get(vm, 0);
                structured_clone(vm, v)
            }),
            ("eval", 1, |vm, a| {
                let v = a.get(vm, 0);
                if !v.is_string() {
                    return Ok(v);
                }
                let text = vm.to_text(v)?;
                vm.eval("eval", &text)
            }),
        ],
    );
}

fn encode(vm: &mut Vm, args: Args, keep: &[u8]) -> JsResult<Value> {
    let v = args.get(vm, 0);
    let s = vm.to_str(v)?;
    let view = vm.heap.view(s);
    let mut out = StrBuf::with_capacity(view.len());
    let mut bad = false;
    for cp in view.code_points() {
        match char::from_u32(cp) {
            Some(c) if c.is_ascii_alphanumeric() || (c.is_ascii() && keep.contains(&(c as u8))) => {
                out.push_unit(c as u16)
            }
            Some(c) => {
                let mut b = [0; 4];
                for b in c.encode_utf8(&mut b).bytes() {
                    out.push_unit(b'%' as u16);
                    for d in [b >> 4, b & 15] {
                        out.push_unit(b"0123456789ABCDEF"[d as usize] as u16);
                    }
                }
            }
            None => bad = true,
        }
    }
    if bad {
        return Err(vm.throw(ErrorType::Uri, "URI malformed"));
    }
    Ok(Value::string(vm.heap.str_from_buf(out)))
}

fn decode(vm: &mut Vm, args: Args, reserved: &[u8]) -> JsResult<Value> {
    let v = args.get(vm, 0);
    let s = vm.to_str(v)?;
    let view = vm.heap.view(s);
    if view.find(StrView::Latin1(b"%"), 0).is_none() {
        return Ok(Value::string(s));
    }
    let hex = |i: usize| {
        let d = |k: usize| view.get(k).and_then(|u| char::from_u32(u as u32)).and_then(|c| c.to_digit(16));
        Some((d(i + 1)? * 16 + d(i + 2)?) as u8)
    };
    let run = || -> Option<StrBuf> {
        let mut out = StrBuf::with_capacity(view.len());
        let mut i = 0;
        while i < view.len() {
            let u = view.at(i);
            if u != b'%' as u16 {
                out.push_unit(u);
                i += 1;
                continue;
            }
            let b = hex(i)?;
            let n = match b {
                0..=0x7f => 1,
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => return None,
            };
            if n == 1 && reserved.contains(&b) {
                out.push_view(view.slice(i, i + 3));
                i += 3;
                continue;
            }
            let mut bytes = vec![b];
            for k in 1..n {
                if view.get(i + k * 3)? != b'%' as u16 {
                    return None;
                }
                bytes.push(hex(i + k * 3)?);
            }
            out.push_str(std::str::from_utf8(&bytes).ok()?);
            i += n * 3;
        }
        Some(out)
    };
    match run() {
        Some(b) => Ok(Value::string(vm.heap.str_from_buf(b))),
        None => Err(vm.throw(ErrorType::Uri, "URI malformed")),
    }
}

/// Defines read-only constants on a constructor or namespace object.
fn constants(vm: &mut Vm, target: ObjId, list: &[(&str, f64)]) {
    for &(name, v) in list {
        let key = vm.heap.key(name);
        vm.heap.define(target, key, Value::num(v), 0);
    }
}

/// Aliases a method under a second key, sharing the function object.
fn alias(vm: &mut Vm, target: ObjId, from: &str, to: PropKey) -> ObjId {
    let key = vm.heap.key(from);
    let v = vm.heap.get_own(target, key).map_or(Value::UNDEFINED, |p| p.value);
    vm.heap.define(target, to, v, attr::HIDDEN);
    v.as_object().unwrap_or(ObjId(0))
}

/// Defines a method keyed by a symbol.
fn symbol_method(vm: &mut Vm, target: ObjId, sym: SymId, name: &str, len: u8, f: NativeFn) -> ObjId {
    let o = vm.native(name, len, f);
    vm.heap.define(target, sym.into(), Value::object(o), attr::HIDDEN);
    o
}
