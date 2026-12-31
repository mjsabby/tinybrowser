//! Promises and the job queue.

use super::*;
use crate::names;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PromiseState {
    Pending,
    Fulfilled,
    Rejected,
}

pub struct PromiseData {
    pub state: PromiseState,
    pub value: Value,
    reactions: Vec<Reaction>,
    /// Somebody looks at the outcome.
    handled: bool,
    /// Resolution has been decided, possibly on another pending promise.
    pub(crate) resolved: bool,
}

/// What to do once a promise settles.
#[derive(Clone, Copy)]
pub enum Reaction {
    /// A `then` call: handlers, and the promise it returned.
    Then { on_ok: Value, on_err: Value, target: Option<ObjId> },
    /// Resume an async function or generator.
    Await(ObjId),
    /// `return()` on a finished async generator.
    GeneratorReturn(ObjId),
}

impl Reaction {
    fn trace(&self, m: &mut Marker<'_>) {
        match self {
            Reaction::Then { on_ok, on_err, target } => {
                m.mark(*on_ok);
                m.mark(*on_err);
                if let Some(t) = target {
                    m.mark(Value::object(*t));
                }
            }
            Reaction::Await(o) | Reaction::GeneratorReturn(o) => m.mark(Value::object(*o)),
        }
    }
}

impl PromiseData {
    pub fn trace(&self, m: &mut Marker<'_>) {
        m.mark(self.value);
        for r in &self.reactions {
            r.trace(m);
        }
    }
}

/// An entry of the microtask queue.
#[derive(Clone, Copy)]
pub enum Job {
    React {
        reaction: Reaction,
        rejected: bool,
        value: Value,
    },
    /// Lets a promise follow a foreign thenable.
    Follow {
        promise: ObjId,
        thenable: Value,
        then: Value,
    },
    Call {
        func: Value,
        arg: Value,
    },
}

impl Job {
    pub(super) fn trace(&self, m: &mut Marker<'_>) {
        match self {
            Job::React { reaction, value, .. } => {
                reaction.trace(m);
                m.mark(*value);
            }
            Job::Follow { promise, thenable, then } => {
                m.mark(Value::object(*promise));
                m.mark(*thenable);
                m.mark(*then);
            }
            Job::Call { func, arg } => {
                m.mark(*func);
                m.mark(*arg);
            }
        }
    }
}

impl Vm {
    pub fn new_promise(&mut self) -> ObjId {
        let p = self.realm.promise_proto;
        self.new_promise_with(p)
    }
    pub(crate) fn new_promise_with(&mut self, proto: ObjId) -> ObjId {
        let data = PromiseData {
            state: PromiseState::Pending,
            value: Value::UNDEFINED,
            reactions: Vec::new(),
            handled: false,
            resolved: false,
        };
        self.heap.new_object(Some(proto), Kind::Promise(Box::new(data)))
    }
    pub(crate) fn promise_data(&mut self, p: ObjId) -> Option<&mut PromiseData> {
        match &mut self.heap[p].kind {
            Kind::Promise(d) => Some(d),
            _ => None,
        }
    }
    pub fn is_promise(&self, v: Value) -> bool {
        v.as_object().is_some_and(|o| matches!(self.heap[o].kind, Kind::Promise(_)))
    }
    /// State and value of a promise, for inspection.
    pub fn promise_state(&self, v: Value) -> Option<(PromiseState, Value)> {
        match &self.heap[v.as_object()?].kind {
            Kind::Promise(d) => Some((d.state, d.value)),
            _ => None,
        }
    }

    fn settle(&mut self, p: ObjId, state: PromiseState, value: Value) {
        let Some(d) = self.promise_data(p) else { return };
        if d.state != PromiseState::Pending {
            return;
        }
        d.state = state;
        d.value = value;
        d.resolved = true;
        let reactions = std::mem::take(&mut d.reactions);
        let rejected = state == PromiseState::Rejected;
        if rejected && !d.handled {
            self.rejections.push(p);
        }
        for reaction in reactions {
            self.heap.charge(64);
            self.jobs.push_back(Job::React { reaction, rejected, value });
        }
    }
    /// Nobody has to be told if this promise is rejected.
    pub fn ignore_rejection(&mut self, p: ObjId) {
        if let Some(d) = self.promise_data(p) {
            d.handled = true;
            self.rejections.retain(|r| *r != p);
        }
    }
    pub fn reject_promise(&mut self, p: ObjId, reason: Value) {
        self.settle(p, PromiseState::Rejected, reason);
    }
    /// Resolves a promise with a value, following it if it is a thenable.
    pub fn resolve_promise(&mut self, p: ObjId, v: Value) {
        if let Some(d) = self.promise_data(p) {
            d.resolved = true;
        }
        let Some(o) = v.as_object() else { return self.settle(p, PromiseState::Fulfilled, v) };
        if o == p {
            let e = self.throw(ErrorType::Type, "Chaining cycle detected for promise #<Promise>");
            return self.reject_promise(p, e.0);
        }
        match self.get(v, names::THEN.into()) {
            Err(t) => self.reject_promise(p, t.0),
            Ok(then) if self.is_callable(then) => {
                self.jobs.push_back(Job::Follow { promise: p, thenable: v, then });
            }
            Ok(_) => self.settle(p, PromiseState::Fulfilled, v),
        }
    }

    /// `PromiseResolve`: promises pass through, anything else is wrapped.
    pub fn promise_resolve(&mut self, v: Value) -> JsResult<ObjId> {
        if let Some(o) = v.as_object() {
            if let Kind::Promise(_) = self.heap[o].kind {
                return Ok(o);
            }
        }
        let p = self.new_promise();
        self.resolve_promise(p, v);
        Ok(p)
    }

    pub(crate) fn add_reaction(&mut self, p: ObjId, reaction: Reaction) {
        let Some(d) = self.promise_data(p) else { return };
        let was_handled = std::mem::replace(&mut d.handled, true);
        let (state, value) = (d.state, d.value);
        if state == PromiseState::Pending {
            d.reactions.push(reaction);
            self.heap.charge(40);
            return;
        }
        let rejected = state == PromiseState::Rejected;
        if rejected && !was_handled {
            self.rejections.retain(|&r| r != p);
        }
        self.heap.charge(64);
        self.jobs.push_back(Job::React { reaction, rejected, value });
    }

    /// `then` on a genuine promise. Handlers that are not callable pass through.
    pub fn promise_then(&mut self, p: ObjId, on_ok: Value, on_err: Value) -> ObjId {
        let target = self.new_promise();
        self.add_reaction(p, Reaction::Then { on_ok, on_err, target: Some(target) });
        target
    }

    pub fn enqueue_job(&mut self, func: Value, arg: Value) {
        self.heap.charge(64);
        self.jobs.push_back(Job::Call { func, arg });
    }

    /// Runs promise jobs until none are left. Exceptions that escape a job are
    /// collected and can be fetched with [`Self::take_uncaught`]; the error case
    /// means that script was interrupted.
    pub fn run_jobs(&mut self) -> JsResult<()> {
        while let Some(job) = self.jobs.pop_front() {
            // An enclosing drain may already be running a job of its own.
            let outer = self.running_job.replace(job);
            let r = self.run_job(job);
            self.running_job = outer;
            if let Err(t) = r {
                if Self::is_interrupt(t) {
                    self.jobs.clear();
                    return Err(t);
                }
                self.uncaught.push(t.0);
            }
        }
        Ok(())
    }

    fn run_job(&mut self, job: Job) -> JsResult<()> {
        match job {
            Job::Call { func, arg } => {
                self.call_open(func, Value::UNDEFINED, &[arg])?;
            }
            Job::Follow { promise, thenable, then } => {
                let (ok, err) = self.resolving_functions(promise);
                if let Err(t) = self.call_open(then, thenable, &[ok, err]) {
                    if Self::is_interrupt(t) {
                        return Err(t);
                    }
                    self.call(err, Value::UNDEFINED, &[t.0])?;
                }
            }
            Job::React { reaction, rejected, value } => match reaction {
                Reaction::Await(id) => {
                    self.resume(id, rejected as u8, value)?;
                    if self.coroutine(id).is_some_and(|c| c.is_async_generator()) {
                        self.drive_async_generator(id)?;
                    }
                }
                Reaction::GeneratorReturn(id) => {
                    self.settle_generator_return(id, rejected, value);
                    self.drive_async_generator(id)?;
                }
                Reaction::Then { on_ok, on_err, target } => {
                    let handler = if rejected { on_err } else { on_ok };
                    let r = if self.is_callable(handler) {
                        self.call_open(handler, Value::UNDEFINED, &[value])
                    } else if rejected {
                        Err(Throw(value))
                    } else {
                        Ok(value)
                    };
                    match (r, target) {
                        (Err(t), _) if Self::is_interrupt(t) => return Err(t),
                        (Ok(v), Some(p)) => self.resolve_promise(p, v),
                        (Err(t), Some(p)) => self.reject_promise(p, t.0),
                        (Err(t), None) => return Err(t),
                        (Ok(_), None) => {}
                    }
                }
            },
        }
        Ok(())
    }

    /// The functions handed to a promise executor.
    pub(crate) fn resolving_functions(&mut self, p: ObjId) -> (Value, Value) {
        // Both share one flag so that only the first call counts.
        let done = self.heap.new_box(Value::FALSE);
        let captures = vec![Value::object(p), done];
        let ok = self.native_closure("", 1, resolve_function, captures.clone());
        let err = self.native_closure("", 1, reject_function, captures);
        (ok, err)
    }

    /// Promises that were rejected without anyone taking notice, with the reasons.
    pub fn take_rejections(&mut self) -> Vec<(ObjId, Value)> {
        let mut out = Vec::new();
        for p in std::mem::take(&mut self.rejections) {
            if let Some(d) = self.promise_data(p) {
                d.handled = true;
                out.push((p, d.value));
            }
        }
        out
    }

    /// Exceptions that nothing caught, and rejections nothing handled.
    pub fn take_uncaught(&mut self) -> Vec<Value> {
        let mut out = std::mem::take(&mut self.uncaught);
        out.extend(self.take_rejections().into_iter().map(|r| r.1));
        out
    }
}

fn already_called(vm: &mut Vm, args: Args) -> Option<ObjId> {
    let done = vm.captured(args, 1).as_box()?;
    if vm.heap[done].is_true() {
        return None;
    }
    vm.heap[done] = Value::TRUE;
    vm.captured(args, 0).as_object()
}

fn resolve_function(vm: &mut Vm, args: Args) -> JsResult<Value> {
    if let Some(p) = already_called(vm, args) {
        let v = args.get(vm, 0);
        vm.resolve_promise(p, v);
    }
    Ok(Value::UNDEFINED)
}

fn reject_function(vm: &mut Vm, args: Args) -> JsResult<Value> {
    if let Some(p) = already_called(vm, args) {
        let v = args.get(vm, 0);
        vm.reject_promise(p, v);
    }
    Ok(Value::UNDEFINED)
}
