//! The iteration protocol, with shortcuts for built-in iterables.
//!
//! An iteration in progress occupies two stack slots. The second one tells what
//! the first is:
//!
//! - an integer: an array, typed array or string walked by index,
//! - `null`: a built-in iterator object stepped directly,
//! - `true`: a generator resumed directly,
//! - `false`: nothing, the iteration is over,
//! - otherwise the `next` method of an arbitrary iterator.

use super::*;
use crate::names::{self, sym};

impl Vm {
    /// Whether the built-in iteration protocol (and `Date` conversion) is
    /// unmodified. The check is redone only after prototypes changed.
    #[inline]
    #[doc(hidden)]
    pub fn intrinsics_intact(&mut self) -> bool {
        self.iter_epoch == self.heap.proto_epoch || self.check_intrinsics()
    }
    /// Where shortcuts are used instead of these methods, with their original values.
    fn shortcuts(&self) -> Vec<(ObjId, PropKey, ObjId)> {
        let r = &self.realm;
        let iterator: PropKey = sym::ITERATOR.into();
        let next: PropKey = names::NEXT.into();
        let mut out = vec![
            (r.array_proto, iterator, r.array_values),
            (r.map_proto, iterator, r.map_entries),
            (r.set_proto, iterator, r.set_values),
            (r.string_proto, iterator, r.string_iterator),
            (r.generator_proto, names::RETURN.into(), r.generator_return),
            (r.date_proto, sym::TO_PRIMITIVE.into(), r.date_to_primitive),
            (r.date_proto, names::VALUE_OF.into(), r.date_value_of),
        ];
        let iterators = [
            (r.array_iterator_proto, r.array_iterator_next),
            (r.map_iterator_proto, r.map_iterator_next),
            (r.set_iterator_proto, r.set_iterator_next),
            (r.string_iterator_proto, r.string_iterator_next),
            (r.regexp_iterator_proto, r.regexp_iterator_next),
            (r.helper_proto, r.helper_next),
            (r.generator_proto, r.generator_next),
        ];
        out.extend(iterators.iter().flat_map(|&(p, f)| [(p, next, f), (p, iterator, r.iterator_itself)]));
        out.extend(r.typed_protos.iter().map(|&p| (p, iterator, r.typed_array_values)));
        out
    }

    /// Has to be done once, so that changes are noticed.
    pub(crate) fn watch_intrinsics(&mut self) {
        let r = &self.realm;
        let more = [r.regexp_proto, r.iterator_proto, r.typed_array_proto];
        for o in self.shortcuts().into_iter().map(|s| s.0).chain(more) {
            self.heap[o].flags |= flag::WATCHED;
        }
    }

    #[cold]
    fn check_intrinsics(&mut self) -> bool {
        let shortcuts = self.shortcuts();
        // Methods can be inherited, but not from anything that a script has put in between.
        let heap = &mut self.heap;
        let mut find = |mut o: ObjId, k| loop {
            match heap.get_own(o, k) {
                Some(p) => return Some(p.value),
                None => o = heap.proto_of(o)?,
            }
        };
        let ok = shortcuts.into_iter().all(|(o, k, want)| find(o, k) == Some(Value::object(want)));
        if ok {
            self.iter_epoch = self.heap.proto_epoch;
        }
        ok
    }

    /// How to step an iterator without calling its methods, if it is a built-in one as it was made.
    pub(crate) fn iterator_shortcut(&mut self, o: ObjId) -> Option<Value> {
        let r = &self.realm;
        let ob = &self.heap[o];
        let is_plain = |o: ObjId| self.heap[self.heap[o].shape].props.is_empty();
        let proto = self.heap.proto_of(o)?;
        let state = match &ob.kind {
            Kind::Iter(_) => {
                let known = [
                    r.array_iterator_proto,
                    r.map_iterator_proto,
                    r.set_iterator_proto,
                    r.string_iterator_proto,
                    r.regexp_iterator_proto,
                    r.helper_proto,
                ];
                known.contains(&proto).then_some(Value::NULL)
            }
            Kind::Coroutine(c) if c.is_plain_generator() && c.state != coroutine::State::Running => {
                // Between them is the `prototype` of the function.
                let g = r.generator_proto;
                let known = proto == g || is_plain(proto) && self.heap.proto_of(proto) == Some(g);
                known.then_some(Value::TRUE)
            }
            _ => None,
        };
        state.filter(|_| is_plain(o)).filter(|_| self.intrinsics_intact())
    }

    /// Whether these are the arguments of a function as they were passed.
    fn is_plain_arguments(&mut self, o: ObjId, count: usize) -> bool {
        let values = Value::object(self.realm.array_values);
        let mut is = |k: PropKey, v| self.heap.get_own(o, k).is_some_and(|p| p.value == v);
        is(names::LENGTH.into(), Value::index(count)) && is(sym::ITERATOR.into(), values)
    }

    /// Opens an iteration over `v`.
    pub(crate) fn get_iterator(&mut self, v: Value) -> JsResult<(Value, Value)> {
        if self.intrinsics_intact() {
            if v.is_string() {
                return Ok((v, Value::ZERO));
            }
            if let Some(o) = v.as_object() {
                let ob = &self.heap[o];
                let plain = self.heap[ob.shape].props.is_empty();
                let proto = self.heap.proto_of(o);
                match &ob.kind {
                    Kind::Array(_) if plain && proto == Some(self.realm.array_proto) => return Ok((v, Value::ZERO)),
                    Kind::TypedArray(t) if plain && proto == Some(self.realm.typed_protos[t.ty as usize]) => {
                        return Ok((v, Value::ZERO));
                    }
                    Kind::Arguments(a) => {
                        let n = a.len();
                        if self.is_plain_arguments(o, n) {
                            return Ok((v, Value::ZERO));
                        }
                    }
                    Kind::Map(_) if plain && proto == Some(self.realm.map_proto) => {
                        let it = self.map_iterator(o, IterKind::Entries);
                        return Ok((it, Value::NULL));
                    }
                    Kind::Set(_) if plain && proto == Some(self.realm.set_proto) => {
                        let it = self.map_iterator(o, IterKind::Values);
                        return Ok((it, Value::NULL));
                    }
                    Kind::Iter(_) | Kind::Coroutine(_) => {
                        if let Some(state) = self.iterator_shortcut(o) {
                            return Ok((v, state));
                        }
                    }
                    _ => {}
                }
            }
        }
        let f = self.get(v, sym::ITERATOR.into())?;
        if !self.is_callable(f) {
            let name = self.operand_name(v);
            return self.type_error(format!("{name} is not iterable"));
        }
        let it = self.call(f, v, &[])?;
        if !it.is_object() {
            return self.type_error("Result of the Symbol.iterator method is not an object");
        }
        let next = self.get(it, names::NEXT.into())?;
        Ok((it, next))
    }

    /// Opens an iteration in two protected stack slots; returns the first.
    pub(crate) fn open_iter(&mut self, v: Value) -> JsResult<usize> {
        let (it, next) = self.get_iterator(v)?;
        let at = self.protect(it);
        self.protect(next);
        Ok(at)
    }

    pub(crate) fn map_iterator(&mut self, target: ObjId, kind: IterKind) -> Value {
        let (state, proto) = match &mut self.heap[target].kind {
            Kind::Map(m) => {
                let cursor = m.cursor();
                (IterState::Map { target, cursor, kind, done: false }, self.realm.map_iterator_proto)
            }
            Kind::Set(m) => {
                let cursor = m.cursor();
                (IterState::Set { target, cursor, kind, done: false }, self.realm.set_iterator_proto)
            }
            _ => (IterState::Exhausted, self.realm.map_iterator_proto),
        };
        Value::object(self.heap.new_object(Some(proto), Kind::Iter(Box::new(state))))
    }

    /// Advances the iteration in slots `at`, `at + 1`.
    pub(crate) fn iter_next(&mut self, at: usize) -> JsResult<Option<Value>> {
        let (it, state) = (self.stack_at(at), self.stack_at(at + 1));
        if state.is_int() {
            let i = state.as_int() as usize;
            let mut step = 1;
            let v = match it.as_object() {
                Some(o) => match &self.heap[o].kind {
                    Kind::Array(v) | Kind::Arguments(v) => match v.get(i) {
                        Some(v) if v.is_hole() => Some(self.get(it, PropKey::Index(i as u32))?),
                        v => v.copied(),
                    },
                    Kind::TypedArray(t) => {
                        let t = *t;
                        self.heap.typed_get(&t, i)
                    }
                    // An array may have turned sparse meanwhile.
                    _ => match self.length_of(it)? {
                        n if (i as f64) < n => Some(self.get(it, PropKey::Index(i as u32))?),
                        _ => None,
                    },
                },
                None => {
                    let s = it.as_string().unwrap_or(names::EMPTY);
                    let view = self.heap.view(s);
                    if i < view.len() {
                        let (_, n) = view.code_point_at(i);
                        step = n;
                        Some(Value::string(self.heap.substr(s, i, i + n)))
                    } else {
                        None
                    }
                }
            };
            self.stack_set(at + 1, if v.is_some() { Value::index(i + step) } else { Value::FALSE });
            return Ok(v);
        }
        if state.is_bool() && !state.is_true() {
            return Ok(None);
        }
        // Whatever goes wrong in the iterator, it must not be closed afterwards.
        self.stack_set(at + 1, Value::FALSE);
        let v = if state.is_null() {
            match it.as_object() {
                Some(o) => self.step_builtin(o)?,
                None => None,
            }
        } else if state.is_true() {
            match it.as_object() {
                Some(o) => {
                    let v = self.resume_generator(o, 0, Value::UNDEFINED)?;
                    if self.outcome == coroutine::Outcome::Yielded { Some(v) } else { None }
                }
                None => None,
            }
        } else {
            let saved = self.sp;
            // Keep the method reachable while its slot reads "finished".
            self.protect(state);
            let r = self.call_open(state, it, &[]);
            self.sp = saved;
            let r = r?;
            if !r.is_object() {
                let t = self.brief(r);
                return self.type_error(format!("Iterator result {t} is not an object"));
            }
            let done = self.get(r, names::DONE.into())?;
            if self.truthy(done) { None } else { Some(self.get(r, names::VALUE.into())?) }
        };
        if v.is_some() {
            self.stack_set(at + 1, state);
        }
        Ok(v)
    }

    /// Ends an iteration early, giving the iterator a chance to clean up.
    pub(crate) fn iter_close(&mut self, at: usize) -> JsResult<()> {
        let (it, state) = (self.stack_at(at), self.stack_at(at + 1));
        self.stack_set(at + 1, Value::FALSE);
        if state.is_int() || (state.is_bool() && !state.is_true()) {
            return Ok(());
        }
        if state.is_true() {
            if let Some(o) = it.as_object() {
                self.resume_generator(o, 2, Value::UNDEFINED)?;
            }
            return Ok(());
        }
        let f = self.get(it, names::RETURN.into())?;
        if f.is_nullish() {
            return Ok(());
        }
        let r = self.call(f, it, &[])?;
        if !r.is_object() {
            return self.type_error("Iterator result is not an object");
        }
        Ok(())
    }
    /// Closes after an error, which takes precedence over any new one.
    pub(crate) fn iter_abort(&mut self, at: usize, t: Throw) -> Throw {
        if Self::is_interrupt(t) {
            return t;
        }
        let slot = self.protect(t.0);
        let r = self.iter_close(at);
        let t = Throw(self.protected(slot));
        match r {
            Err(e) if Self::is_interrupt(e) => e,
            _ => t,
        }
    }

    /// Collects the rest of an iteration.
    pub(crate) fn iter_collect(&mut self, at: usize) -> JsResult<Vec<Value>> {
        if let (Some(o), state) = (self.stack_at(at).as_object(), self.stack_at(at + 1)) {
            if let (Kind::Array(v), true) = (&self.heap[o].kind, state.is_int()) {
                let rest = v[(state.as_int() as usize).min(v.len())..].iter().map(|v| v.or_undefined()).collect();
                self.stack_set(at + 1, Value::FALSE);
                return Ok(rest);
            }
        }
        // The items must stay alive while the iterator runs script.
        let list = self.new_array(Vec::new());
        self.protect(list);
        while let Some(v) = self.iter_next(at)? {
            if let Some(o) = list.as_object() {
                if let Kind::Array(a) = &mut self.heap[o].kind {
                    a.push(v);
                }
                self.heap.charge(8);
            }
            self.tick()?;
        }
        match list.as_object().map(|o| &mut self.heap[o].kind) {
            Some(Kind::Array(a)) => Ok(std::mem::take(a)),
            _ => Ok(Vec::new()),
        }
    }

    /// All values of an iterable.
    pub fn iterate_to_vec(&mut self, v: Value) -> JsResult<Vec<Value>> {
        let saved = self.sp;
        let r = self.open_iter(v).and_then(|at| self.iter_collect(at));
        self.sp = saved;
        r
    }

    pub(crate) fn iter_result(&mut self, value: Value, done: bool) -> Value {
        let o = self.new_object();
        self.heap.define(o, names::VALUE.into(), value, attr::ALL);
        self.heap.define(o, names::DONE.into(), Value::bool(done), attr::ALL);
        Value::object(o)
    }

    // ---- for-in --------------------------------------------------------

    /// Collects the enumerable string keys of an object and its prototypes.
    pub(crate) fn for_in_keys(&mut self, v: Value) -> JsResult<Vec<Value>> {
        if v.is_nullish() {
            return Ok(Vec::new());
        }
        let mut cur = Some(self.to_object(v)?);
        let mut out = Vec::new();
        let mut seen: std::collections::HashSet<PropKey> = Default::default();
        let mut first = true;
        while let Some(o) = cur {
            let next = self.proto_of(o)?;
            // Built-in prototypes have nothing enumerable; skip the bookkeeping.
            let keys = self.own_keys(o)?;
            for k in keys {
                if matches!(k, PropKey::Name(n) if n.is_symbol()) {
                    continue;
                }
                let Some(p) = self.get_own(o, k)? else { continue };
                let enumerable = p.attrs & attr::E != 0;
                if first && next.is_none() {
                    if enumerable {
                        out.push(self.heap.key_to_value(k));
                    }
                } else if (enumerable || first) && seen.insert(k) && enumerable {
                    out.push(self.heap.key_to_value(k));
                }
            }
            first = false;
            cur = next;
        }
        Ok(out)
    }
}

// ---- instructions of `for`-`in`, `for await` and `yield*` ----------------

impl Vm {
    /// Next key of a `for`-`in` loop, skipping properties deleted meanwhile.
    pub(super) fn for_in_next(&mut self, at: usize) -> JsResult<Option<Value>> {
        let (keys, object) = (self.stack_at(at), self.stack_at(at + 2));
        loop {
            let i = self.stack_at(at + 1).as_int();
            let key = match keys.as_object().map(|o| &self.heap[o].kind) {
                Some(Kind::Array(v)) => v.get(i as usize).copied(),
                _ => None,
            };
            let Some(k) = key else { return Ok(None) };
            self.stack_set(at + 1, Value::int(i + 1));
            let Some(o) = object.as_object() else { return Ok(Some(k)) };
            let key = self.to_key(k)?;
            if self.heap.get_own(o, key).is_some() || self.has_property(o, key)? {
                return Ok(Some(k));
            }
        }
    }

    pub(super) fn get_async_iterator(&mut self, v: Value) -> JsResult<(Value, Value)> {
        let f = self.get(v, sym::ASYNC_ITERATOR.into())?;
        if f.is_nullish() {
            let (it, state) = self.get_iterator(v)?;
            let wrapped = self.async_from_sync(it, state);
            let next = self.get(wrapped, names::NEXT.into())?;
            return Ok((wrapped, next));
        }
        if !self.is_callable(f) {
            let name = self.operand_name(v);
            return self.type_error(format!("{name} is not async iterable"));
        }
        let it = self.call(f, v, &[])?;
        if !it.is_object() {
            return self.type_error("Result of the Symbol.asyncIterator method is not an object");
        }
        let next = self.get(it, names::NEXT.into())?;
        Ok((it, next))
    }

    /// Adapts a synchronous iteration to the asynchronous protocol.
    fn async_from_sync(&mut self, it: Value, state: Value) -> Value {
        let o = self.new_object();
        let list = self.new_array(vec![it, state]);
        for (name, mode) in [("next", 0), ("throw", 1), ("return", 2)] {
            let f = self.native_closure(name, 1, async_step, vec![list, Value::int(mode)]);
            let key = self.heap.key(name);
            self.heap.define(o, key, f, attr::HIDDEN);
        }
        Value::object(o)
    }

    /// Calls `return()` on an async iterator that is abandoned early.
    pub(super) fn async_close(&mut self, it: Value) -> JsResult<Value> {
        let f = self.get(it, names::RETURN.into())?;
        if f.is_nullish() { Ok(Value::UNDEFINED) } else { self.call(f, it, &[]) }
    }

    /// Takes an iterator result apart: value, and whether iteration is done.
    pub(super) fn unpack_result(&mut self, r: Value) -> JsResult<(Value, bool)> {
        if !r.is_object() {
            let t = self.brief(r);
            return self.type_error(format!("Iterator result {t} is not an object"));
        }
        let done = self.get(r, names::DONE.into())?;
        let v = self.get(r, names::VALUE.into())?;
        Ok((v, self.truthy(done)))
    }

    /// One step of `yield*`: passes the resumption on to the inner iterator, whose
    /// state is at `at`, and returns its result object.
    pub(super) fn delegate(&mut self, at: usize, mode: u8, v: Value, is_async: bool) -> JsResult<Value> {
        let (it, state) = (self.stack_at(at), self.stack_at(at + 1));
        let simple = state.is_int() || state.is_null() || state.is_bool();
        if simple && !state.is_true() {
            // Built-in iterators ignore the value and have no `throw`.
            return match mode {
                0 => {
                    let r = self.iter_next(at)?;
                    Ok(self.iter_result(r.unwrap_or(Value::UNDEFINED), r.is_none()))
                }
                1 => {
                    self.iter_close(at)?;
                    self.type_error("The iterator does not provide a 'throw' method")
                }
                _ => {
                    self.iter_close(at)?;
                    Ok(self.iter_result(v, true))
                }
            };
        }
        if state.is_true() {
            let Some(g) = it.as_object() else { return Ok(Value::UNDEFINED) };
            let r = self.resume_generator(g, mode, v)?;
            let done = self.outcome == coroutine::Outcome::Returned;
            return Ok(self.iter_result(r, done));
        }
        if mode == 0 {
            return self.call(state, it, &[v]);
        }
        let name = if mode == 1 { names::THROW } else { names::RETURN };
        let f = self.get(it, name.into())?;
        if !f.is_nullish() {
            return self.call(f, it, &[v]);
        }
        if mode == 1 {
            if !is_async {
                self.iter_close(at)?;
            }
            return self.type_error("The iterator does not provide a 'throw' method");
        }
        Ok(self.iter_result(v, true))
    }
}

fn async_step(vm: &mut Vm, args: Args) -> JsResult<Value> {
    let list = vm.captured(args, 0);
    let mode = vm.captured(args, 1).as_int() as u8;
    let promise = vm.new_promise();
    vm.protect(Value::object(promise));
    let step = |vm: &mut Vm| -> JsResult<(Value, bool)> {
        let at = vm.sp;
        for i in 0..2 {
            let v = vm.get(list, PropKey::Index(i))?;
            vm.protect(v);
        }
        let v = args.get(vm, 0);
        let r = vm.delegate(at, mode, v, false);
        for i in 0..2 {
            let v = vm.stack_at(at + i as usize);
            vm.set(list, PropKey::Index(i), v)?;
        }
        vm.unpack_result(r?)
    };
    match step(vm) {
        Ok((v, done)) => {
            // The value itself is awaited, then wrapped again.
            let inner = match vm.promise_resolve(v) {
                Ok(p) => p,
                Err(t) => {
                    vm.reject_promise(promise, t.0);
                    return Ok(Value::object(promise));
                }
            };
            let wrap = vm.native_closure("", 1, wrap_result, vec![Value::bool(done)]);
            vm.add_reaction(
                inner,
                promise::Reaction::Then { on_ok: wrap, on_err: Value::UNDEFINED, target: Some(promise) },
            );
        }
        Err(t) => vm.reject_promise(promise, t.0),
    }
    Ok(Value::object(promise))
}

fn wrap_result(vm: &mut Vm, args: Args) -> JsResult<Value> {
    let done = vm.captured(args, 0).is_true();
    let v = args.get(vm, 0);
    Ok(vm.iter_result(v, done))
}
