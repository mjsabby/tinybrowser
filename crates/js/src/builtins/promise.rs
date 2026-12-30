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
                check_this(vm, a)?;
                let v = a.get(vm, 0);
                Ok(Value::object(vm.promise_resolve(v)?))
            }),
            ("reject", 1, |vm, a| {
                check_this(vm, a)?;
                let p = vm.new_promise();
                vm.reject_promise(p, a.get(vm, 0));
                Ok(Value::object(p))
            }),
            ("withResolvers", 0, |vm, a| {
                check_this(vm, a)?;
                let p = vm.new_promise();
                let (ok, err) = vm.resolving_functions(p);
                let o = vm.new_object();
                for (k, v) in [(names::PROMISE, Value::object(p)), (names::RESOLVE, ok), (names::REJECT, err)] {
                    vm.heap.define(o, k.into(), v, attr::ALL);
                }
                Ok(Value::object(o))
            }),
            ("try", 1, |vm, a| {
                check_this(vm, a)?;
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

/// The static methods need a constructor as `this`, though its results are
/// always plain promises.
fn check_this(vm: &mut Vm, a: Args) -> JsResult<()> {
    if !vm.is_constructor(a.this(vm)) {
        return vm.type_error("Promise static method called on non-constructor");
    }
    Ok(())
}

fn combine(vm: &mut Vm, a: Args, mode: Mode) -> JsResult<Value> {
    check_this(vm, a)?;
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
    // Shared by the handlers: collected values, and how many are missing. The
    // count includes the loop below, so that nothing finishes early.
    let values = vm.new_array(Vec::new());
    vm.protect(values);
    let left = vm.heap.new_box(Value::int(1));
    vm.protect(left);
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
    let (ok, err): (NativeFn, NativeFn) = match mode {
        Mode::All => (|vm, a| collect(vm, a, Mode::All, false), settle_err),
        Mode::Settled => (|vm, a| collect(vm, a, Mode::Settled, false), |vm, a| collect(vm, a, Mode::Settled, true)),
        Mode::Any => (settle_ok, |vm, a| collect(vm, a, Mode::Any, true)),
        Mode::Race => (settle_ok, settle_err),
    };
    // Script may have replaced `Promise.resolve`, or be calling this on a
    // subclass that has its own.
    let ctor = a.this(vm);
    let resolve = vm.get(ctor, names::RESOLVE.into())?;
    vm.expect_callable(resolve)?;
    let plain = ctor.as_object() == Some(vm.realm.promise_ctor)
        && matches!(resolve.as_object().map(|o| &vm.heap[o].kind), Some(Kind::Native(_)));
    vm.protect(resolve);
    let at = vm.open_iter(src)?;
    let mut i = 0;
    while let Some(v) = vm.iter_next(at)? {
        let captures = vec![target, values, left, Value::index(i)];
        let on_ok = vm.native_closure("", 1, ok, captures.clone());
        let on_err = vm.native_closure("", 1, err, captures);
        vm.append(values, Value::UNDEFINED);
        count(vm, left, 1);
        let r = if plain { vm.promise_resolve(v).map(Value::object) } else { vm.call(resolve, ctor, &[v]) };
        let r = r.and_then(|p| {
            let known = p.as_object().filter(|&o| {
                matches!(vm.heap[o].kind, Kind::Promise(_)) && vm.heap.proto_of(o) == Some(vm.realm.promise_proto)
            });
            let then = vm.get(p, names::THEN.into())?;
            match (known, then.as_object().map(|o| &vm.heap[o].kind)) {
                (Some(o), Some(Kind::Native(_))) => {
                    vm.add_reaction(o, Reaction::Then { on_ok, on_err, target: None });
                }
                _ => {
                    vm.expect_callable(then)?;
                    vm.call(then, p, &[on_ok, on_err])?;
                }
            }
            Ok(())
        });
        if let Err(t) = r {
            return Err(vm.iter_abort(at, t));
        }
        i += 1;
        vm.tick()?;
    }
    if count(vm, left, -1) == 0 && mode != Mode::Race {
        finish(vm, mode, result, values);
    }
    Ok(())
}

/// Adjusts the number of outstanding promises.
fn count(vm: &mut Vm, left: Value, by: i32) -> i32 {
    let Some(b) = left.as_box() else { return 1 };
    let n = vm.heap[b].as_int() + by;
    vm.heap[b] = Value::int(n);
    n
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
    let left = vm.captured(a, 2);
    if let (0, Some(p)) = (count(vm, left, -1), vm.captured(a, 0).as_object()) {
        finish(vm, mode, p, values);
    }
    Ok(Value::UNDEFINED)
}
