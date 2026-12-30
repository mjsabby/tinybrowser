//! `Promise`.

use super::*;
use crate::vm::promise::Reaction;

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.promise_proto;
    let c = vm.constructor("Promise", 1, construct, p);
    vm.realm.promise_ctor = c;
    vm.tag(p, "Promise");
    vm.methods(
        p,
        &[
            ("then", 2, |vm, a| {
                let this = a.this(vm);
                match this.as_object().filter(|_| vm.is_promise(this)) {
                    Some(p) => {
                        let (ok, err) = (a.get(vm, 0), a.get(vm, 1));
                        Ok(Value::object(vm.promise_then(p, ok, err)))
                    }
                    None => vm.type_error("Promise.prototype.then called on incompatible receiver"),
                }
            }),
            ("catch", 1, |vm, a| {
                let (this, f) = (a.this(vm), a.get(vm, 0));
                vm.invoke(this, "then", &[Value::UNDEFINED, f])
            }),
            ("finally", 1, |vm, a| {
                let (this, f) = (a.this(vm), a.get(vm, 0));
                if !vm.is_callable(f) {
                    return vm.invoke(this, "then", &[f, f]);
                }
                let ok = vm.native_closure("", 1, |vm, a| after_finally(vm, a, false), vec![f]);
                let err = vm.native_closure("", 1, |vm, a| after_finally(vm, a, true), vec![f]);
                vm.invoke(this, "then", &[ok, err])
            }),
        ],
    );
    vm.methods(
        c,
        &[
            ("resolve", 1, |vm, a| {
                let v = a.get(vm, 0);
                Ok(Value::object(vm.promise_resolve(v)?))
            }),
            ("reject", 1, |vm, a| {
                let p = vm.new_promise();
                vm.reject_promise(p, a.get(vm, 0));
                Ok(Value::object(p))
            }),
            ("withResolvers", 0, |vm, _| {
                let p = vm.new_promise();
                let (ok, err) = vm.resolving_functions(p);
                let o = vm.new_object();
                for (k, v) in [(names::PROMISE, Value::object(p)), (names::RESOLVE, ok), (names::REJECT, err)] {
                    vm.heap.define(o, k.into(), v, attr::ALL);
                }
                Ok(Value::object(o))
            }),
            ("try", 1, |vm, a| {
                let f = a.get(vm, 0);
                let list = a.collect(vm, 1);
                let p = vm.new_promise();
                vm.protect(Value::object(p));
                match vm.call_open(f, Value::UNDEFINED, &list) {
                    Ok(v) => vm.resolve_promise(p, v),
                    Err(t) if Vm::is_interrupt(t) => return Err(t),
                    Err(t) => vm.reject_promise(p, t.0),
                }
                Ok(Value::object(p))
            }),
            ("all", 1, |vm, a| combine(vm, a, Mode::All)),
            ("allSettled", 1, |vm, a| combine(vm, a, Mode::Settled)),
            ("any", 1, |vm, a| combine(vm, a, Mode::Any)),
            ("race", 1, |vm, a| combine(vm, a, Mode::Race)),
        ],
    );
}

fn construct(vm: &mut Vm, a: Args) -> JsResult<Value> {
    if !a.is_construct() {
        return vm.type_error("Promise constructor cannot be invoked without 'new'");
    }
    let f = a.get(vm, 0);
    if !vm.is_callable(f) {
        let t = vm.brief(f);
        return vm.type_error(format!("Promise resolver {t} is not a function"));
    }
    let proto = vm.realm.promise_proto;
    let proto = vm.proto_from(a.new_target(), proto)?;
    let p = vm.new_promise_with(proto);
    vm.protect(Value::object(p));
    let (ok, err) = vm.resolving_functions(p);
    vm.protect(err);
    if let Err(t) = vm.call_open(f, Value::UNDEFINED, &[ok, err]) {
        if Vm::is_interrupt(t) {
            return Err(t);
        }
        vm.call(err, Value::UNDEFINED, &[t.0])?;
    }
    Ok(Value::object(p))
}

/// Runs a `finally` handler, then passes the original outcome on.
fn after_finally(vm: &mut Vm, a: Args, rejected: bool) -> JsResult<Value> {
    let f = vm.captured(a, 0);
    let outcome = a.get(vm, 0);
    let r = vm.call_open(f, Value::UNDEFINED, &[])?;
    let p = vm.promise_resolve(r)?;
    let pass: NativeFn = if rejected {
        |vm, a| Err(Throw(vm.captured(a, 0)))
    } else {
        |vm, a| Ok(vm.captured(a, 0))
    };
    let pass = vm.native_closure("", 0, pass, vec![outcome]);
    Ok(Value::object(vm.promise_then(p, pass, Value::UNDEFINED)))
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    All,
    Settled,
    Any,
    Race,
}

fn combine(vm: &mut Vm, a: Args, mode: Mode) -> JsResult<Value> {
    let result = vm.new_promise();
    vm.protect(Value::object(result));
    if let Err(t) = subscribe(vm, a, mode, result) {
        if Vm::is_interrupt(t) {
            return Err(t);
        }
        vm.reject_promise(result, t.0);
    }
    Ok(Value::object(result))
}

fn subscribe(vm: &mut Vm, a: Args, mode: Mode, result: ObjId) -> JsResult<()> {
    let src = a.get(vm, 0);
    let list = vm.iterate_to_vec(src)?;
    let n = list.len();
    // Shared by the handlers: collected values, and how many are missing.
    let values = vm.new_array(vec![Value::UNDEFINED; n]);
    let left = vm.heap.new_box(Value::index(n));
    if n == 0 && mode != Mode::Race {
        finish(vm, mode, result, values);
        return Ok(());
    }
    let target = Value::object(result);
    let settle_ok: NativeFn = |vm, a| {
        if let Some(p) = vm.captured(a, 0).as_object() {
            let v = a.get(vm, 0);
            vm.resolve_promise(p, v);
        }
        Ok(Value::UNDEFINED)
    };
    let settle_err: NativeFn = |vm, a| {
        if let Some(p) = vm.captured(a, 0).as_object() {
            let v = a.get(vm, 0);
            vm.reject_promise(p, v);
        }
        Ok(Value::UNDEFINED)
    };
    for (i, v) in list.into_iter().enumerate() {
        let captures = vec![target, values, left, Value::index(i)];
        let (ok, err): (NativeFn, NativeFn) = match mode {
            Mode::All => (|vm, a| collect(vm, a, Mode::All, false), settle_err),
            Mode::Settled => {
                (|vm, a| collect(vm, a, Mode::Settled, false), |vm, a| collect(vm, a, Mode::Settled, true))
            }
            Mode::Any => (settle_ok, |vm, a| collect(vm, a, Mode::Any, true)),
            Mode::Race => (settle_ok, settle_err),
        };
        let on_ok = vm.native_closure("", 1, ok, captures.clone());
        let on_err = vm.native_closure("", 1, err, captures);
        let p = vm.promise_resolve(v)?;
        vm.add_reaction(p, Reaction::Then { on_ok, on_err, target: None });
    }
    Ok(())
}

fn finish(vm: &mut Vm, mode: Mode, result: ObjId, values: Value) {
    if mode == Mode::Any {
        let e = vm.throw(ErrorType::Aggregate, "All promises were rejected");
        if let Some(o) = e.0.as_object() {
            vm.heap.define(o, names::ERRORS.into(), values, attr::HIDDEN);
        }
        vm.reject_promise(result, e.0);
    } else {
        vm.resolve_promise(result, values);
    }
}

/// Handler that records one outcome and finishes after the last.
fn collect(vm: &mut Vm, a: Args, mode: Mode, rejected: bool) -> JsResult<Value> {
    let (values, index) = (vm.captured(a, 1), vm.captured(a, 3));
    if index.is_undefined() {
        return Ok(index);
    }
    // Each handler counts once.
    vm.set_captured(a, 3, Value::UNDEFINED);
    let mut v = a.get(vm, 0);
    if mode == Mode::Settled {
        let o = vm.new_object();
        let (status, key) = if rejected { (names::REJECTED, names::REASON) } else { (names::FULFILLED, names::VALUE) };
        vm.heap.define(o, names::STATUS.into(), Value::string(status), attr::ALL);
        vm.heap.define(o, key.into(), v, attr::ALL);
        v = Value::object(o);
    }
    if let (Some(o), Some(i)) = (values.as_object(), index.as_index()) {
        vm.heap.define(o, PropKey::Index(i), v, attr::ALL);
    }
    if let Some(b) = vm.captured(a, 2).as_box() {
        let n = vm.heap[b].as_int() - 1;
        vm.heap[b] = Value::int(n);
        if let (0, Some(p)) = (n, vm.captured(a, 0).as_object()) {
            finish(vm, mode, p, values);
        }
    }
    Ok(Value::UNDEFINED)
}
