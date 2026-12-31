//! `Function` and its relatives.

use super::*;
use crate::names::sym;

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.function_proto;
    vm.constructor("Function", 1, |vm, a| dynamic(vm, a, "function"), p);
    vm.methods(
        p,
        &[
            ("call", 1, |vm, a| {
                let (f, this) = (a.this(vm), a.get(vm, 0));
                let list = a.collect(vm, 1);
                vm.call_open(f, this, &list)
            }),
            ("apply", 2, |vm, a| {
                let (f, this, list) = (a.this(vm), a.get(vm, 0), a.get(vm, 1));
                let list = if list.is_nullish() { Vec::new() } else { vm.list_from_array_like(list)? };
                vm.call_open(f, this, &list)
            }),
            ("bind", 1, bind),
            ("toString", 0, to_string),
        ],
    );
    let h = vm.native("[Symbol.hasInstance]", 1, |vm, a| {
        let (c, v) = (a.this(vm), a.get(vm, 0));
        if !vm.is_callable(c) {
            return Ok(Value::FALSE);
        }
        Ok(Value::bool(vm.ordinary_instance_of(v, c)?))
    });
    vm.realm.has_instance = h;
    vm.heap.define(p, sym::HAS_INSTANCE.into(), Value::object(h), 0);

    let r = &vm.realm;
    let kinds: [(ObjId, Option<ObjId>, &str, NativeFn); 3] = [
        (r.async_function_proto, None, "AsyncFunction", |vm, a| dynamic(vm, a, "async function")),
        (r.generator_function_proto, Some(r.generator_proto), "GeneratorFunction", |vm, a| dynamic(vm, a, "function*")),
        (r.async_generator_function_proto, Some(r.async_generator_proto), "AsyncGeneratorFunction", |vm, a| {
            dynamic(vm, a, "async function*")
        }),
    ];
    for (proto, instances, name, f) in kinds {
        // These constructors are reachable only through instances.
        let c = vm.native_fn(name, 1, f, true);
        vm.heap.define(c, names::PROTOTYPE.into(), Value::object(proto), 0);
        vm.heap.define(proto, names::CONSTRUCTOR.into(), Value::object(c), attr::C);
        vm.tag(proto, name);
        if let Some(i) = instances {
            vm.heap.define(proto, names::PROTOTYPE.into(), Value::object(i), attr::C);
            vm.heap.define(i, names::CONSTRUCTOR.into(), Value::object(proto), attr::C);
        }
    }
}

/// `new Function(params, body)`.
fn dynamic(vm: &mut Vm, a: Args, head: &str) -> JsResult<Value> {
    let mut params = Vec::new();
    for i in 0..a.len() {
        let v = a.get(vm, i);
        params.push(vm.to_text(v)?);
    }
    let body = params.pop().unwrap_or_default();
    let text = format!("({head} anonymous({}\n) {{\n{body}\n}})", params.join(","));
    let mut source = crate::bytecode::Source::new("anonymous", &text);
    source.dynamic = true;
    vm.run_source(source, true)
}

fn bind(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let f = a.this(vm);
    let Some(id) = f.as_object().filter(|_| vm.is_callable(f)) else {
        return vm.type_error("Bind must be called on a function");
    };
    let own = vm.get_own(id, names::LENGTH.into())?;
    let len = if own.is_some() { vm.get(f, names::LENGTH.into())? } else { Value::ZERO };
    let len = if len.is_number() { vm.to_integer(len)? } else { 0.0 };
    let name = vm.get(f, names::NAME.into())?;
    let proto = vm.proto_of(id)?;
    let bound = Bound { target: f, this_val: a.get(vm, 0), args: a.collect(vm, 1) };
    let bound_args = bound.args.len() as f64;
    let o = vm.heap.new_object(proto, Kind::Bound(Box::new(bound)));
    vm.heap.define(o, names::LENGTH.into(), Value::num((len - bound_args).max(0.0)), attr::C);
    let prefix = vm.str("bound ");
    let name = match (prefix.as_string(), name.as_string()) {
        (Some(a), Some(b)) => vm.concat(a, b)?,
        _ => prefix,
    };
    vm.heap.define(o, names::NAME.into(), name, attr::C);
    Ok(Value::object(o))
}

fn to_string(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let f = a.this(vm);
    let Some(o) = f.as_object().filter(|_| vm.is_callable(f)) else {
        return vm.type_error("Function.prototype.toString requires that 'this' be a Function");
    };
    if let Kind::Closure(c) = &vm.heap[o].kind {
        let func = c.func.clone();
        return Ok(vm.str(func.source.slice(func.span)));
    }
    let name = match &vm.heap[o].kind {
        Kind::Native(n) => Some(n.name),
        Kind::NativeClosure(n) => Some(n.native.name),
        Kind::HostFn(h) => Some(h.name),
        _ => None,
    };
    let name = name.map(|n| vm.heap.str_to_rust(n)).unwrap_or_default();
    Ok(vm.str(&format!("function {name}() {{ [native code] }}")))
}
