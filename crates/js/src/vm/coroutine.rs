//! Generators and async functions.
//!
//! A suspended function is its register window copied into an object. Resuming
//! copies the window back onto the stack and continues at the saved position.

use super::promise::Reaction;
use super::*;
use crate::bytecode::Op;
use std::collections::VecDeque;

/// How a coroutine gave up control.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Yielded,
    Returned,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// Before the first instruction of the body.
    Start,
    /// At a `yield`.
    Yielded,
    /// Running, or an async function waiting for a promise.
    Running,
    /// An async generator settling the operand of `return()`.
    Returning,
    Done,
}

pub const NEXT: u8 = 0;
pub const THROW: u8 = 1;
pub const RETURN: u8 = 2;

/// A pending `next` / `throw` / `return` call on an async generator.
pub struct Request {
    pub mode: u8,
    pub value: Value,
    pub promise: ObjId,
}

pub struct Coroutine {
    closure: Rc<Closure>,
    /// Callee, `this`, then the remaining registers.
    pub regs: Vec<Value>,
    pc: u32,
    argc: u32,
    new_target: Value,
    pub state: State,
    /// Async functions: the promise for the result.
    pub promise: Option<ObjId>,
    /// Async generators: calls waiting their turn.
    pub queue: VecDeque<Request>,
}

impl Coroutine {
    pub fn is_plain_generator(&self) -> bool {
        self.closure.func.is_generator && !self.closure.func.is_async
    }
    pub fn is_async_generator(&self) -> bool {
        self.closure.func.is_generator && self.closure.func.is_async
    }
    pub fn trace(&self, m: &mut Marker<'_>) {
        m.mark_closure(&self.closure);
        m.mark_all(&self.regs);
        m.mark(self.new_target);
        if let Some(p) = self.promise {
            m.mark(Value::object(p));
        }
        for r in &self.queue {
            m.mark(r.value);
            m.mark(Value::object(r.promise));
        }
    }
}

/// What the interpreter does after a frame was suspended.
pub(crate) enum Suspended {
    /// Return from the interpreter loop.
    Exit(Value),
    /// Go on in the calling frame.
    Caller,
}

impl Vm {
    pub(crate) fn coroutine(&mut self, id: ObjId) -> Option<&mut Coroutine> {
        match &mut self.heap[id].kind {
            Kind::Coroutine(c) => Some(c),
            _ => None,
        }
    }

    fn set_state(&mut self, id: ObjId, state: State) {
        if let Some(c) = self.coroutine(id) {
            c.state = state;
            if state == State::Done {
                c.regs = Vec::new();
            }
        }
    }

    /// Moves the top frame into its coroutine object, creating that if needed.
    fn save_frame(&mut self, state: State) -> (Frame, ObjId) {
        let f = self.frames.pop().expect("suspending needs a frame");
        let n = f.closure.func.nregs as usize;
        let from = f.base as usize - 1;
        let window = &self.stack[from..from + n + 1];
        if let Some(id) = f.coroutine {
            if let Kind::Coroutine(c) = &mut self.heap[id].kind {
                c.regs.clear();
                c.regs.extend(window.iter().map(|&b| Value::from_bits(b)));
                c.pc = f.pc;
                c.state = state;
            }
            return (f, id);
        }
        let regs = window.iter().map(|&b| Value::from_bits(b)).collect();
        let c = Coroutine {
            closure: f.closure.clone(),
            regs,
            pc: f.pc,
            argc: f.argc,
            new_target: f.new_target,
            state,
            promise: None,
            queue: VecDeque::new(),
        };
        let id = self.heap.new_object(None, Kind::Coroutine(Box::new(c)));
        self.heap.charge(n * 8 + 128);
        (f, id)
    }

    fn leave(&mut self, f: &Frame, v: Value) -> Suspended {
        if f.flags & ENTRY != 0 {
            return Suspended::Exit(v);
        }
        self.stack[f.dst as usize] = v.bits();
        Suspended::Caller
    }

    /// The end of a generator's prologue: hand the generator object out.
    pub(crate) fn start_generator(&mut self) -> JsResult<Suspended> {
        let f = &self.frames[self.frames.len() - 1];
        let callee = self.stack_at(f.base as usize - 1);
        let default =
            if f.closure.func.is_async { self.realm.async_generator_proto } else { self.realm.generator_proto };
        let proto = self.proto_from(callee, default)?;
        let (f, id) = self.save_frame(State::Start);
        self.heap.set_proto(id, Some(proto));
        Ok(self.leave(&f, Value::object(id)))
    }

    /// Suspends the running async function until `v` settles.
    pub(crate) fn suspend_await(&mut self, v: Value) -> JsResult<Suspended> {
        // `then` lookups of foreign thenables happen while still in the frame.
        let p = self.promise_resolve(v)?;
        let first = self.frames[self.frames.len() - 1].coroutine.is_none();
        let (f, id) = self.save_frame(State::Running);
        let mut result = Value::UNDEFINED;
        if first {
            let promise = self.new_promise();
            if let Some(c) = self.coroutine(id) {
                c.promise = Some(promise);
            }
            result = Value::object(promise);
        }
        self.add_reaction(p, Reaction::Await(id));
        Ok(self.leave(&f, result))
    }

    /// Suspends the running generator at a `yield`.
    pub(crate) fn suspend_yield(&mut self, v: Value) -> Suspended {
        let (f, id) = self.save_frame(State::Yielded);
        self.outcome = Outcome::Yielded;
        if f.closure.func.is_async {
            if let Some(r) = self.coroutine(id).and_then(|c| c.queue.pop_front()) {
                let v = self.iter_result(v, false);
                self.resolve_promise(r.promise, v);
            }
        }
        self.leave(&f, v)
    }

    /// Turns the result of a finished coroutine frame into what its caller sees.
    pub(crate) fn finish_coroutine(&mut self, f: &Frame, r: Result<Value, Throw>) -> JsResult<Value> {
        self.outcome = Outcome::Returned;
        let func = &f.closure.func;
        if let Some(id) = f.coroutine {
            self.set_state(id, State::Done);
        }
        if !func.is_async || matches!(r, Err(t) if Self::is_interrupt(t)) {
            return r;
        }
        if func.is_generator {
            let Some(id) = f.coroutine else { return r };
            if let Some(req) = self.coroutine(id).and_then(|c| c.queue.pop_front()) {
                match r {
                    Ok(v) => {
                        let v = self.iter_result(v, true);
                        self.resolve_promise(req.promise, v);
                    }
                    Err(t) => self.reject_promise(req.promise, t.0),
                }
            }
            return Ok(Value::UNDEFINED);
        }
        let known = f.coroutine.and_then(|id| self.coroutine(id).and_then(|c| c.promise));
        let p = match known {
            Some(p) => p,
            None => self.new_promise(),
        };
        match r {
            Ok(v) => self.resolve_promise(p, v),
            Err(t) => self.reject_promise(p, t.0),
        }
        Ok(Value::object(p))
    }

    /// Continues a suspended coroutine, delivering a value or an exception at
    /// the point where it stopped.
    pub(crate) fn resume(&mut self, id: ObjId, mode: u8, value: Value) -> JsResult<Value> {
        let at = self.sp;
        let limit = self.stack.len();
        let depth = self.frames.len();
        let Some(c) = self.coroutine(id) else { return Ok(Value::UNDEFINED) };
        if at + c.regs.len() + 1024 > limit || depth >= MAX_FRAMES {
            return self.range_error("Maximum call stack size exceeded");
        }
        c.state = State::Running;
        let regs = std::mem::take(&mut c.regs);
        let frame = Frame {
            closure: c.closure.clone(),
            base: at as u32 + 1,
            pc: c.pc,
            dst: at as u32,
            argc: c.argc,
            flags: ENTRY,
            new_target: c.new_target,
            coroutine: Some(id),
        };
        for (slot, v) in self.stack[at..].iter_mut().zip(&regs) {
            *slot = v.bits();
        }
        self.sp = at + regs.len();
        // Keep the allocation for the next suspension.
        if let Some(c) = self.coroutine(id) {
            c.regs = regs;
            c.regs.clear();
        }
        let func = &frame.closure.func;
        match func.code[frame.pc as usize - 1] {
            Op::Yield(d, _) => {
                self.stack[at + 1 + d as usize] = value.bits();
                self.stack[at + 1 + func.mode_reg as usize] = Value::int(mode as i32).bits();
            }
            Op::Await(d, _) => self.stack[at + 1 + d as usize] = value.bits(),
            _ => {}
        }
        self.frames.push(frame);
        let r = self.run_nested(if mode == THROW { Some(Throw(value)) } else { None });
        self.sp = at;
        r
    }

    /// `next` / `throw` / `return` of a plain generator. The value is a bare
    /// yielded or returned value; `self.outcome` tells which.
    pub(crate) fn resume_generator(&mut self, id: ObjId, mode: u8, value: Value) -> JsResult<Value> {
        let state = match self.coroutine(id) {
            Some(c) => c.state,
            None => State::Done,
        };
        match state {
            State::Running | State::Returning => return self.type_error("Generator is already running"),
            State::Start if mode != NEXT => self.set_state(id, State::Done),
            State::Start | State::Yielded => return self.resume(id, mode, value),
            State::Done => {}
        }
        self.outcome = Outcome::Returned;
        match mode {
            NEXT => Ok(Value::UNDEFINED),
            THROW => Err(Throw(value)),
            _ => Ok(value),
        }
    }

    // ---- async generators ----------------------------------------------

    /// Queues a request and returns the promise for its result.
    pub(crate) fn async_generator_request(&mut self, id: ObjId, mode: u8, value: Value) -> JsResult<Value> {
        let promise = self.new_promise();
        if let Some(c) = self.coroutine(id) {
            c.queue.push_back(Request { mode, value, promise });
        }
        // Later requests keep the generator, and with it this promise, alive.
        self.protect(Value::object(promise));
        self.drive_async_generator(id)?;
        Ok(Value::object(promise))
    }

    /// Serves queued requests until the generator waits for something.
    pub(crate) fn drive_async_generator(&mut self, id: ObjId) -> JsResult<()> {
        loop {
            let Some(c) = self.coroutine(id) else { return Ok(()) };
            let Some(r) = c.queue.front() else { return Ok(()) };
            let (mode, value, promise, state) = (r.mode, r.value, r.promise, c.state);
            match state {
                State::Running | State::Returning => return Ok(()),
                State::Start if mode != NEXT => self.set_state(id, State::Done),
                State::Start | State::Yielded => {
                    self.resume(id, mode, value)?;
                }
                State::Done => {
                    if mode == RETURN {
                        self.set_state(id, State::Returning);
                        match self.promise_resolve(value) {
                            Ok(p) => self.add_reaction(p, Reaction::GeneratorReturn(id)),
                            Err(t) => self.settle_generator_return(id, true, t.0),
                        }
                        continue;
                    }
                    if let Some(c) = self.coroutine(id) {
                        c.queue.pop_front();
                    }
                    if mode == THROW {
                        self.reject_promise(promise, value);
                    } else {
                        let v = self.iter_result(Value::UNDEFINED, true);
                        self.resolve_promise(promise, v);
                    }
                }
            }
        }
    }

    /// The operand of a `return()` on a finished async generator has settled.
    pub(crate) fn settle_generator_return(&mut self, id: ObjId, rejected: bool, value: Value) {
        self.set_state(id, State::Done);
        if let Some(r) = self.coroutine(id).and_then(|c| c.queue.pop_front()) {
            if rejected {
                self.reject_promise(r.promise, value);
            } else {
                let v = self.iter_result(value, true);
                self.resolve_promise(r.promise, v);
            }
        }
    }
}
