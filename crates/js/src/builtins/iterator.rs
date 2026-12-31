//! Iterator objects, `Iterator` helpers and generator prototypes.

use super::*;
use crate::names::sym;
use crate::vm::coroutine::{NEXT, Outcome, RETURN, THROW};

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.iterator_proto;
    let c = vm.constructor(
        "Iterator",
        0,
        |vm, a| {
            if !a.is_construct() || a.new_target() == a.callee(vm) {
                return vm.type_error("Abstract class Iterator not directly constructable");
            }
            let p = vm.realm.iterator_proto;
            let p = vm.proto_from(a.new_target(), p)?;
            Ok(Value::object(vm.heap.new_object(Some(p), Kind::Ordinary)))
        },
        p,
    );
    vm.methods(c, &[("from", 1, iterator_from), ("concat", 0, iterator_concat)]);
    symbol_method(vm, p, sym::ITERATOR, "[Symbol.iterator]", 0, |vm, a| Ok(a.this(vm)));
    symbol_method(vm, p, sym::DISPOSE, "[Symbol.dispose]", 0, |vm, a| {
        let it = a.this(vm);
        let f = vm.get(it, names::RETURN.into())?;
        if !f.is_nullish() {
            vm.call(f, it, &[])?;
        }
        Ok(Value::UNDEFINED)
    });
    vm.tag(p, "Iterator");
    vm.methods(
        p,
        &[
            ("map", 1, |vm, a| helper(vm, a, HelperOp::Map)),
            ("filter", 1, |vm, a| helper(vm, a, HelperOp::Filter)),
            ("take", 1, |vm, a| helper(vm, a, HelperOp::Take)),
            ("drop", 1, |vm, a| helper(vm, a, HelperOp::Drop)),
            ("flatMap", 1, |vm, a| helper(vm, a, HelperOp::FlatMap)),
            ("toArray", 0, |vm, a| {
                let it = a.this(vm);
                let at = open_direct(vm, it)?;
                let list = vm.iter_collect(at)?;
                Ok(vm.new_array(list))
            }),
            ("forEach", 1, |vm, a| {
                consume(vm, a, |_, _, _| None)?;
                Ok(Value::UNDEFINED)
            }),
            ("some", 1, |vm, a| {
                let r = consume(vm, a, |vm, _, r| if vm.truthy(r) { Some(Value::TRUE) } else { None })?;
                Ok(r.unwrap_or(Value::FALSE))
            }),
            ("every", 1, |vm, a| {
                let r = consume(vm, a, |vm, _, r| if vm.truthy(r) { None } else { Some(Value::FALSE) })?;
                Ok(r.unwrap_or(Value::TRUE))
            }),
            ("find", 1, |vm, a| {
                let r = consume(vm, a, |vm, v, r| if vm.truthy(r) { Some(v) } else { None })?;
                Ok(r.unwrap_or(Value::UNDEFINED))
            }),
            ("reduce", 1, reduce),
        ],
    );

    let ap = vm.realm.async_iterator_proto;
    symbol_method(vm, ap, sym::ASYNC_ITERATOR, "[Symbol.asyncIterator]", 0, |vm, a| Ok(a.this(vm)));

    let r = &vm.realm;
    let builtin = [
        (r.array_iterator_proto, "Array Iterator"),
        (r.map_iterator_proto, "Map Iterator"),
        (r.set_iterator_proto, "Set Iterator"),
        (r.string_iterator_proto, "String Iterator"),
        (r.regexp_iterator_proto, "RegExp String Iterator"),
        (r.helper_proto, "Iterator Helper"),
    ];
    for (p, tag) in builtin {
        let next = vm.native("next", 0, |vm, a| {
            let it = a.this(vm);
            let Some(o) = it.as_object().filter(|&o| matches!(vm.heap[o].kind, Kind::Iter(_))) else {
                return vm.type_error("next method called on incompatible receiver");
            };
            let v = vm.step_builtin(o)?;
            Ok(vm.iter_result(v.unwrap_or(Value::UNDEFINED), v.is_none()))
        });
        vm.heap.define(p, names::NEXT.into(), Value::object(next), attr::HIDDEN);
        vm.tag(p, tag);
        match tag {
            "Array Iterator" => vm.realm.array_iterator_next = next,
            "Map Iterator" => vm.realm.map_iterator_next = next,
            "Set Iterator" => vm.realm.set_iterator_next = next,
            "String Iterator" => vm.realm.string_iterator_next = next,
            "RegExp String Iterator" => vm.realm.regexp_iterator_next = next,
            _ => vm.realm.helper_next = next,
        }
    }
    let (helper_proto, wrap_proto) = (vm.realm.helper_proto, vm.realm.wrap_proto);
    vm.methods(helper_proto, &[("return", 0, close_helper)]);
    vm.methods(
        wrap_proto,
        &[
            ("next", 0, |vm, a| {
                let (iter, next) = wrapped(vm, a)?;
                vm.call(next, iter, &[])
            }),
            ("return", 0, |vm, a| {
                let (iter, _) = wrapped(vm, a)?;
                let f = vm.get(iter, names::RETURN.into())?;
                if f.is_nullish() { Ok(vm.iter_result(Value::UNDEFINED, true)) } else { vm.call(f, iter, &[]) }
            }),
        ],
    );

    let g = vm.realm.generator_proto;
    vm.methods(
        g,
        &[
            ("next", 1, |vm, a| generator(vm, a, NEXT)),
            ("return", 1, |vm, a| generator(vm, a, RETURN)),
            ("throw", 1, |vm, a| generator(vm, a, THROW)),
        ],
    );
    let ip = vm.realm.iterator_proto;
    let method =
        |vm: &mut Vm, o, k: PropKey| vm.heap.get_own(o, k).and_then(|p| p.value.as_object()).unwrap_or(ObjId(0));
    vm.realm.generator_next = method(vm, g, names::NEXT.into());
    vm.realm.generator_return = method(vm, g, names::RETURN.into());
    vm.realm.iterator_itself = method(vm, ip, sym::ITERATOR.into());
    vm.tag(g, "Generator");
    let g = vm.realm.async_generator_proto;
    vm.methods(
        g,
        &[
            ("next", 1, |vm, a| async_generator(vm, a, NEXT)),
            ("return", 1, |vm, a| async_generator(vm, a, RETURN)),
            ("throw", 1, |vm, a| async_generator(vm, a, THROW)),
        ],
    );
    vm.tag(g, "AsyncGenerator");
}

fn generator(vm: &mut Vm, a: Args, mode: u8) -> JsResult<Value> {
    let v = a.get(vm, 0);
    match a.this(vm).as_object().filter(|&o| matches!(&vm.heap[o].kind, Kind::Coroutine(c) if c.is_plain_generator())) {
        Some(o) => {
            let r = vm.resume_generator(o, mode, v)?;
            let done = vm.outcome == Outcome::Returned;
            Ok(vm.iter_result(r, done))
        }
        None => vm.type_error("next method called on incompatible receiver"),
    }
}

fn async_generator(vm: &mut Vm, a: Args, mode: u8) -> JsResult<Value> {
    let v = a.get(vm, 0);
    match a.this(vm).as_object().filter(|&o| matches!(&vm.heap[o].kind, Kind::Coroutine(c) if c.is_async_generator())) {
        Some(o) => vm.async_generator_request(o, mode, v),
        None => {
            let e = vm.throw(ErrorType::Type, "next method called on incompatible receiver");
            let p = vm.new_promise();
            vm.reject_promise(p, e.0);
            Ok(Value::object(p))
        }
    }
}

fn wrapped(vm: &mut Vm, a: Args) -> JsResult<(Value, Value)> {
    if let Some(Kind::Iter(s)) = a.this(vm).as_object().map(|o| &vm.heap[o].kind) {
        if let IterState::Wrap { iter, next } = **s {
            return Ok((iter, next));
        }
    }
    vm.type_error("not a wrapped iterator")
}

/// Opens an iteration over an iterator (not an iterable) in two stack slots.
fn open_direct(vm: &mut Vm, it: Value) -> JsResult<usize> {
    if !it.is_object() {
        return vm.type_error("Iterator helper called on non-object");
    }
    let next = direct_state(vm, it)?;
    let at = vm.protect(it);
    vm.protect(next);
    Ok(at)
}

/// The stepping state for an iterator object: a shortcut marker if it is one of
/// the engine's own, else its `next` method.
fn direct_state(vm: &mut Vm, it: Value) -> JsResult<Value> {
    if let Some(state) = it.as_object().and_then(|o| vm.iterator_shortcut(o)) {
        return Ok(state);
    }
    vm.get(it, names::NEXT.into())
}

/// Closes an iterator that will not be used because of a bad argument.
fn reject(vm: &mut Vm, it: Value, t: Throw) -> Throw {
    let at = vm.protect(it);
    vm.protect(Value::UNDEFINED);
    vm.iter_abort(at, t)
}

/// Runs the callback over the rest of an iterator until `decide` has an answer.
fn consume(vm: &mut Vm, a: Args, decide: fn(&mut Vm, Value, Value) -> Option<Value>) -> JsResult<Option<Value>> {
    let it = a.this(vm);
    let cb = helper_callback(vm, a)?;
    let at = open_direct(vm, it)?;
    let item = vm.protect(Value::UNDEFINED);
    let mut i = 0;
    while let Some(v) = vm.iter_next(at)? {
        vm.set_protected(item, v);
        match vm.run_callback(&cb, &[v, Value::index(i)]) {
            Ok(r) => {
                if let Some(r) = decide(vm, v, r) {
                    vm.iter_close(at)?;
                    return Ok(Some(r));
                }
            }
            Err(t) => return Err(vm.iter_abort(at, t)),
        }
        i += 1;
    }
    Ok(None)
}

fn helper_callback(vm: &mut Vm, a: Args) -> JsResult<crate::vm::Callback> {
    let it = a.this(vm);
    if !it.is_object() {
        return vm.type_error("Iterator helper called on non-object");
    }
    vm.callback(a.get(vm, 0), Value::UNDEFINED).map_err(|t| reject(vm, it, t))
}

fn reduce(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let it = a.this(vm);
    let cb = helper_callback(vm, a)?;
    let at = open_direct(vm, it)?;
    let acc = vm.protect(a.get(vm, 1));
    let mut i = 0;
    if a.len() < 2 {
        match vm.iter_next(at)? {
            Some(v) => vm.set_protected(acc, v),
            None => return vm.type_error("Reduce of a done iterator with no initial value"),
        }
        i = 1;
    }
    while let Some(v) = vm.iter_next(at)? {
        match vm.run_callback(&cb, &[vm.protected(acc), v, Value::index(i)]) {
            Ok(r) => vm.set_protected(acc, r),
            Err(t) => return Err(vm.iter_abort(at, t)),
        }
        i += 1;
    }
    Ok(vm.protected(acc))
}

fn new_iter(vm: &mut Vm, proto: ObjId, state: IterState) -> Value {
    Value::object(vm.heap.new_object(Some(proto), Kind::Iter(Box::new(state))))
}

fn helper(vm: &mut Vm, a: Args, op: HelperOp) -> JsResult<Value> {
    let iter = a.this(vm);
    if !iter.is_object() {
        return vm.type_error("Iterator helper called on non-object");
    }
    let arg = a.get(vm, 0);
    let (mut func, mut remaining) = (Value::UNDEFINED, 0.0);
    if matches!(op, HelperOp::Take | HelperOp::Drop) {
        let n = vm.to_num(arg).map_err(|t| reject(vm, iter, t))?.trunc();
        if n.is_nan() || n < 0.0 {
            let t = vm.brief(arg);
            let e = vm.throw(ErrorType::Range, &format!("{t} must be positive"));
            return Err(reject(vm, iter, e));
        }
        remaining = n;
    } else {
        func = vm.expect_callable(arg).map_err(|t| reject(vm, iter, t))?;
    }
    let next = direct_state(vm, iter)?;
    let state = Helper {
        op,
        iter,
        next,
        func,
        remaining,
        counter: 0.0,
        inner: None,
        started: false,
        running: false,
        done: false,
    };
    let p = vm.realm.helper_proto;
    Ok(new_iter(vm, p, IterState::Helper(state)))
}

fn iterator_from(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let v = a.get(vm, 0);
    if !v.is_object() && !v.is_string() {
        let t = vm.brief(v);
        return vm.type_error(format!("{t} is not an object"));
    }
    let f = vm.get(v, sym::ITERATOR.into())?;
    let it = if f.is_nullish() { v } else { vm.call(f, v, &[])? };
    let Some(o) = it.as_object() else { return vm.type_error("Iterator.from called on non-object") };
    let mut p = Some(o);
    while let Some(o) = p {
        if o == vm.realm.iterator_proto {
            return Ok(it);
        }
        p = vm.proto_of(o)?;
    }
    let next = vm.get(it, names::NEXT.into())?;
    let p = vm.realm.wrap_proto;
    Ok(new_iter(vm, p, IterState::Wrap { iter: it, next }))
}

fn iterator_concat(vm: &mut Vm, a: Args) -> JsResult<Value> {
    for v in a.collect(vm, 0) {
        if !v.is_object() {
            let t = vm.brief(v);
            return vm.type_error(format!("{t} is not an object"));
        }
        let f = vm.get(v, sym::ITERATOR.into())?;
        vm.expect_callable(f)?;
    }
    // The same as flattening a list of the arguments.
    let list = vm.new_array(a.collect(vm, 0));
    let identity = vm.native("", 1, |vm, a| Ok(a.get(vm, 0)));
    let p = vm.realm.array_iterator_proto;
    let iter = new_iter(vm, p, IterState::Array { target: list, index: 0, kind: IterKind::Values });
    let state = Helper {
        op: HelperOp::FlatMap,
        iter,
        next: Value::NULL,
        func: Value::object(identity),
        remaining: 0.0,
        counter: 0.0,
        inner: None,
        started: false,
        running: false,
        done: false,
    };
    let p = vm.realm.helper_proto;
    Ok(new_iter(vm, p, IterState::Helper(state)))
}

fn state(vm: &mut Vm, o: ObjId) -> Option<&mut IterState> {
    match &mut vm.heap[o].kind {
        Kind::Iter(s) => Some(s),
        _ => None,
    }
}
fn helper_state(vm: &mut Vm, o: ObjId) -> Option<&mut Helper> {
    match state(vm, o) {
        Some(IterState::Helper(h)) => Some(h),
        _ => None,
    }
}

fn close_helper(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let me = a.this(vm);
    let Some(o) = me.as_object() else { return vm.type_error("not an iterator helper") };
    let Some(h) = helper_state(vm, o) else { return vm.type_error("not an iterator helper") };
    if h.running {
        return vm.type_error("Generator is already running");
    }
    if !std::mem::replace(&mut h.done, true) {
        let (iter, next, inner) = (h.iter, h.next, h.inner.take());
        if let Some((it, st)) = inner {
            let at = vm.protect(it);
            vm.protect(st);
            vm.iter_close(at)?;
        }
        let at = vm.protect(iter);
        vm.protect(next);
        vm.iter_close(at)?;
    }
    Ok(vm.iter_result(Value::UNDEFINED, true))
}

impl Vm {
    /// Advances one of the built-in iterator objects.
    pub(crate) fn step_builtin(&mut self, o: ObjId) -> JsResult<Option<Value>> {
        let Some(st) = state(self, o) else { return Ok(None) };
        match st {
            IterState::Exhausted => Ok(None),
            IterState::Array { target, index, kind } => {
                let (target, i, kind) = (*target, *index, *kind);
                *index += 1;
                let len = match target.as_object().map(|t| &self.heap[t].kind) {
                    Some(Kind::TypedArray(t)) => t.length as f64,
                    _ => self.length_of(target)?,
                };
                if i as f64 >= len {
                    if let Some(s) = state(self, o) {
                        *s = IterState::Exhausted;
                    }
                    return Ok(None);
                }
                if kind == IterKind::Keys {
                    return Ok(Some(Value::uint(i)));
                }
                let v = self.get(target, PropKey::Index(i))?;
                Ok(Some(if kind == IterKind::Values { v } else { self.new_array(vec![Value::uint(i), v]) }))
            }
            IterState::Map { target, cursor, kind, done } => {
                let (target, cursor, kind, was_done) = (*target, cursor.clone(), *kind, *done);
                let entry = match &self.heap[target].kind {
                    Kind::Map(m) if !was_done => m.advance(&cursor),
                    _ => None,
                };
                let Some((k, v)) = entry else {
                    if let Some(s) = state(self, o) {
                        *s = IterState::Exhausted;
                    }
                    return Ok(None);
                };
                let k = if kind == IterKind::Values { k } else { self.unmap_key(k) };
                Ok(Some(match kind {
                    IterKind::Keys => k,
                    IterKind::Values => v,
                    IterKind::Entries => self.new_array(vec![k, v]),
                }))
            }
            IterState::Set { target, cursor, kind, done } => {
                let (target, cursor, kind, was_done) = (*target, cursor.clone(), *kind, *done);
                let entry = match &self.heap[target].kind {
                    Kind::Set(m) if !was_done => m.advance(&cursor),
                    _ => None,
                };
                let Some((k, _)) = entry else {
                    if let Some(s) = state(self, o) {
                        *s = IterState::Exhausted;
                    }
                    return Ok(None);
                };
                let k = self.unmap_key(k);
                Ok(Some(if kind == IterKind::Entries { self.new_array(vec![k, k]) } else { k }))
            }
            IterState::String { string, pos } => {
                let (s, at) = (*string, *pos as usize);
                let view = self.heap.view(s);
                if at >= view.len() {
                    return Ok(None);
                }
                let (_, n) = view.code_point_at(at);
                if let Some(IterState::String { pos, .. }) = state(self, o) {
                    *pos += n as u32;
                }
                Ok(Some(Value::string(self.heap.substr(s, at, at + n))))
            }
            IterState::RegExpMatches { .. } => super::regexp::next_match(self, o),
            IterState::Wrap { .. } => Ok(None),
            IterState::Helper(h) => {
                if h.running {
                    return self.type_error("Generator is already running");
                }
                if h.done {
                    return Ok(None);
                }
                h.running = true;
                h.started = true;
                let saved = self.sp;
                let r = self.step_helper(o);
                self.sp = saved;
                if let Some(h) = helper_state(self, o) {
                    h.running = false;
                    if !matches!(r, Ok(Some(_))) {
                        h.done = true;
                    }
                }
                r
            }
        }
    }

    fn step_helper(&mut self, o: ObjId) -> JsResult<Option<Value>> {
        let Some(h) = helper_state(self, o) else { return Ok(None) };
        let (op, func, inner) = (h.op, h.func, h.inner);
        let (iter, next) = (h.iter, h.next);
        self.protect(Value::object(o));
        let at = self.protect(iter);
        self.protect(next);
        let sub = self.protect(inner.map_or(Value::UNDEFINED, |i| i.0));
        self.protect(inner.map_or(Value::FALSE, |i| i.1));
        let item = self.protect(Value::UNDEFINED);
        let bump = |vm: &mut Vm| match helper_state(vm, o) {
            Some(h) => {
                h.counter += 1.0;
                Value::num(h.counter - 1.0)
            }
            None => Value::ZERO,
        };
        loop {
            match op {
                HelperOp::FlatMap => {
                    if !matches!(self.stack_at(sub + 1), s if s == Value::FALSE) {
                        let v = match self.iter_next(sub) {
                            Ok(v) => v,
                            Err(t) => return Err(self.iter_abort(at, t)),
                        };
                        if let Some(v) = v {
                            let state = (self.stack_at(sub), self.stack_at(sub + 1));
                            if let Some(h) = helper_state(self, o) {
                                h.inner = Some(state);
                            }
                            return Ok(Some(v));
                        }
                        if let Some(h) = helper_state(self, o) {
                            h.inner = None;
                        }
                    }
                    let Some(v) = self.iter_next(at)? else { return Ok(None) };
                    let i = bump(self);
                    let opened = self.call_open(func, Value::UNDEFINED, &[v, i]).and_then(|r| {
                        if !r.is_object() {
                            let t = self.brief(r);
                            return self.type_error(format!("{t} is not an object"));
                        }
                        self.get_iterator_flattenable(r)
                    });
                    match opened {
                        Ok((it, st)) => {
                            self.stack_set(sub, it);
                            self.stack_set(sub + 1, st);
                        }
                        Err(t) => return Err(self.iter_abort(at, t)),
                    }
                }
                HelperOp::Take => {
                    let left = helper_state(self, o).map_or(0.0, |h| {
                        h.remaining -= 1.0;
                        h.remaining
                    });
                    if left < 0.0 {
                        self.iter_close(at)?;
                        return Ok(None);
                    }
                    return self.iter_next(at);
                }
                HelperOp::Drop => {
                    let left = helper_state(self, o).map_or(0.0, |h| std::mem::replace(&mut h.remaining, 0.0));
                    let mut i = 0.0;
                    while i < left {
                        if self.iter_next(at)?.is_none() {
                            return Ok(None);
                        }
                        i += 1.0;
                    }
                    return self.iter_next(at);
                }
                HelperOp::Map | HelperOp::Filter => {
                    let Some(v) = self.iter_next(at)? else { return Ok(None) };
                    self.set_protected(item, v);
                    let i = bump(self);
                    match self.call_open(func, Value::UNDEFINED, &[v, i]) {
                        Ok(r) if op == HelperOp::Map => return Ok(Some(r)),
                        Ok(r) => {
                            if self.truthy(r) {
                                return Ok(Some(v));
                            }
                        }
                        Err(t) => return Err(self.iter_abort(at, t)),
                    }
                }
            }
        }
    }

    /// Accepts both iterables and bare iterators.
    fn get_iterator_flattenable(&mut self, v: Value) -> JsResult<(Value, Value)> {
        let f = self.get(v, sym::ITERATOR.into())?;
        if f.is_nullish() {
            return Ok((v, direct_state(self, v)?));
        }
        self.get_iterator(v)
    }
}
