//! Calling and constructing.

use super::*;
use crate::names;

impl Vm {
    pub(crate) fn make_closure(&mut self, func: Rc<FuncProto>, upvals: Vec<Value>, this_val: Value) -> ObjId {
        let r = &self.realm;
        let proto = match (func.is_async, func.is_generator) {
            (false, false) => r.function_proto,
            (true, false) => r.async_function_proto,
            (false, true) => r.generator_function_proto,
            (true, true) => r.async_generator_function_proto,
        };
        let c = Closure {
            func,
            upvals: upvals.into_boxed_slice(),
            this_val,
            home: Cell::new(Value::UNDEFINED),
            fields: Cell::new(Value::UNDEFINED),
        };
        let shape = self.heap.root_shape(Some(proto));
        let mut o = Object::new(shape, Kind::Closure(Rc::new(c)));
        o.flags |= flag::LAZY_FN;
        self.heap.alloc(o)
    }

    #[cold]
    pub(super) fn stack_overflow<T>(&mut self) -> JsResult<T> {
        self.range_error("Maximum call stack size exceeded")
    }

    /// Enters a script function whose callee, `this` and arguments are on the
    /// stack already.
    #[inline]
    pub(crate) fn push_frame(
        &mut self,
        closure: Rc<Closure>,
        base: usize,
        argc: usize,
        dst: usize,
        flags: u8,
        new_target: Value,
    ) -> JsResult<()> {
        let f = &closure.func;
        let top = base + (f.nregs as usize).max(argc + 1);
        if top + 1024 > self.stack.len() || self.frames.len() >= MAX_FRAMES {
            return self.stack_overflow();
        }
        for i in argc..f.nparams as usize {
            self.stack[base + 1 + i] = Value::UNDEFINED.bits();
        }
        if f.is_arrow() {
            let t = closure.this_val;
            let t = match t.as_box() {
                Some(b) => self.heap[b],
                None => t,
            };
            self.stack[base] = t.bits();
        }
        self.sp = top;
        self.frames.push(Frame {
            closure,
            base: base as u32,
            pc: 0,
            dst: dst as u32,
            argc: argc as u32,
            flags,
            new_target,
            coroutine: None,
        });
        Ok(())
    }

    /// Runs the frame just pushed (or an exception into it) to completion.
    pub(crate) fn run_nested(&mut self, pending: Option<Throw>) -> JsResult<Value> {
        if self.native_depth >= MAX_NATIVE_DEPTH || crate::stack::is_low() {
            self.frames.pop();
            return self.stack_overflow();
        }
        self.native_depth += 1;
        let r = self.run(pending);
        self.native_depth -= 1;
        r
    }

    /// Calls a function. Collection is held off meanwhile, so the caller may
    /// keep unprotected handles; long-running callers should prefer
    /// [`Self::call_open`].
    pub fn call(&mut self, f: Value, this: Value, args: &[Value]) -> JsResult<Value> {
        self.gc_blocked += 1;
        let r = self.call_open(f, this, args);
        self.gc_blocked -= 1;
        r
    }

    /// Calls a function during which garbage may be collected: every handle the
    /// caller still needs must be reachable or protected.
    pub fn call_open(&mut self, f: Value, this: Value, args: &[Value]) -> JsResult<Value> {
        let saved = self.sp;
        let base = self.push_args(f, this, args)?;
        let r = self.call_at(base, args.len());
        self.sp = saved;
        r
    }

    /// Lays out a call on top of the stack; returns the index of `this`.
    pub(super) fn push_args(&mut self, f: Value, this: Value, args: &[Value]) -> JsResult<usize> {
        let base = self.sp + 1;
        if base + args.len() + 1024 > self.stack.len() {
            return self.stack_overflow();
        }
        self.stack[base - 1] = f.bits();
        self.stack[base] = this.bits();
        for (slot, a) in self.stack[base + 1..].iter_mut().zip(args) {
            *slot = a.bits();
        }
        self.sp = base + 1 + args.len();
        Ok(base)
    }

    /// Calls the function below `base` with the `argc` arguments above it.
    pub(crate) fn call_at(&mut self, base: usize, argc: usize) -> JsResult<Value> {
        let f = self.stack_at(base - 1);
        let Some(id) = f.as_object() else { return self.not_callable(f) };
        let args = Args { base: base as u32, argc: argc as u32, new_target: Value::UNDEFINED };
        match &self.heap[id].kind {
            Kind::Closure(c) => {
                let c = c.clone();
                if c.func.is_class_ctor() {
                    return self.class_without_new(&c);
                }
                self.push_frame(c, base, argc, base - 1, ENTRY, Value::UNDEFINED)?;
                self.run_nested(None)
            }
            // What follows can end up here again without any script in between.
            _ if crate::stack::is_low() => self.stack_overflow(),
            Kind::Native(n) => (n.func)(self, args),
            Kind::NativeClosure(n) => (n.native.func)(self, args),
            Kind::HostFn(h) => {
                let h = h.clone();
                (h.func)(self, args)
            }
            Kind::Bound(b) => {
                let (target, this) = (b.target, b.this_val);
                let mut list = b.args.clone();
                list.extend(args.collect(self, 0));
                self.call_open(target, this, &list)
            }
            Kind::Proxy(p) if p.callable => {
                let list = args.collect(self, 0);
                let this = self.stack_at(base);
                self.proxy_call(id, this, list)
            }
            _ => self.not_callable(f),
        }
    }

    #[cold]
    pub(crate) fn class_without_new<T>(&mut self, c: &Closure) -> JsResult<T> {
        let n = self.heap.str_to_rust(c.func.name);
        self.type_error(format!("Class constructor {n} cannot be invoked without 'new'"))
    }

    pub fn is_constructor(&self, mut v: Value) -> bool {
        while let Some(o) = v.as_object() {
            return match &self.heap[o].kind {
                Kind::Closure(c) => c.func.is_ctor(),
                Kind::Native(n) => n.ctor,
                Kind::Bound(b) => {
                    v = b.target;
                    continue;
                }
                Kind::Proxy(p) => p.ctor,
                _ => false,
            };
        }
        false
    }

    /// `new f(...args)`; collection is held off meanwhile.
    pub fn construct(&mut self, f: Value, args: &[Value], new_target: Value) -> JsResult<Value> {
        let saved = self.sp;
        let base = self.push_args(f, Value::UNDEFINED, args)?;
        self.gc_blocked += 1;
        let r = self.construct_at(base, args.len(), new_target);
        self.gc_blocked -= 1;
        self.sp = saved;
        r
    }

    /// The prototype for an object made by `new_target`.
    pub fn proto_from(&mut self, new_target: Value, default: ObjId) -> JsResult<ObjId> {
        if new_target.is_undefined() {
            return Ok(default);
        }
        let p = self.get(new_target, names::PROTOTYPE.into())?;
        Ok(p.as_object().unwrap_or(default))
    }

    pub(crate) fn construct_at(&mut self, base: usize, argc: usize, new_target: Value) -> JsResult<Value> {
        let f = self.stack_at(base - 1);
        let Some(id) = f.as_object().filter(|_| self.is_constructor(f)) else { return self.not_constructor(f) };
        match &self.heap[id].kind {
            Kind::Closure(c) => {
                let c = c.clone();
                self.prepare_this(&c, base, new_target)?;
                self.push_frame(c, base, argc, base - 1, ENTRY | CONSTRUCT, new_target)?;
                self.run_nested(None)
            }
            _ if crate::stack::is_low() => self.stack_overflow(),
            Kind::Native(n) => {
                let func = n.func;
                func(self, Args { base: base as u32, argc: argc as u32, new_target })
            }
            Kind::Bound(b) => {
                let target = b.target;
                let mut list = b.args.clone();
                let nt = if new_target == f { target } else { new_target };
                list.extend((0..argc).map(|i| self.stack_at(base + 1 + i)));
                self.construct(target, &list, nt)
            }
            _ => {
                let list = (0..argc).map(|i| self.stack_at(base + 1 + i)).collect();
                self.proxy_construct(id, list, new_target)
            }
        }
    }

    /// Creates `this` for a constructor call (derived classes bind it later).
    #[inline]
    pub(crate) fn prepare_this(&mut self, c: &Closure, base: usize, new_target: Value) -> JsResult<()> {
        let this = if c.func.kind == crate::bytecode::FuncKind::Derived {
            Value::UNINIT
        } else {
            let proto = self.proto_from(new_target, self.realm.object_proto)?;
            Value::object(self.heap.new_object(Some(proto), Kind::Ordinary))
        };
        self.stack_set(base, this);
        Ok(())
    }

    #[cold]
    pub(crate) fn not_constructor<T>(&mut self, v: Value) -> JsResult<T> {
        let name = self.operand_name(v);
        self.type_error(format!("{name} is not a constructor"))
    }

    /// Looks a method up and calls it.
    pub fn invoke(&mut self, v: Value, name: &str, args: &[Value]) -> JsResult<Value> {
        let f = self.get_str(v, name)?;
        if !self.is_callable(f) {
            return self.type_error(format!("{name} is not a function"));
        }
        self.call(f, v, args)
    }

    /// Checks that an argument is callable.
    pub(crate) fn expect_callable(&mut self, v: Value) -> JsResult<Value> {
        if self.is_callable(v) {
            return Ok(v);
        }
        let t = self.brief(v);
        self.type_error(format!("{t} is not a function"))
    }

    /// `CreateListFromArrayLike`.
    pub(crate) fn list_from_array_like(&mut self, v: Value) -> JsResult<Vec<Value>> {
        let Some(o) = v.as_object() else {
            return self.type_error("CreateListFromArrayLike called on non-object");
        };
        if let Kind::Array(a) | Kind::Arguments(a) = &self.heap[o].kind {
            if a.iter().all(|v| !v.is_hole()) {
                return Ok(a.clone());
            }
        }
        let len = self.length_of(v)?;
        if len > 10_000_000.0 {
            return self.range_error("Invalid array length");
        }
        (0..len as u32).map(|i| self.get(v, PropKey::Index(i))).collect()
    }
    /// The `length` of an array-like.
    pub(crate) fn length_of(&mut self, v: Value) -> JsResult<f64> {
        if let Some(o) = v.as_object() {
            if let Some(n) = self.heap.array_len(o) {
                return Ok(n as f64);
            }
            if let Kind::TypedArray(t) = &self.heap[o].kind {
                return Ok(self.heap.typed_len(t) as f64);
            }
        }
        let l = self.get(v, names::LENGTH.into())?;
        self.to_length(l)
    }
}

/// A function a built-in is going to call over and over.
pub(crate) struct Callback {
    func: Value,
    this: Value,
    closure: Option<Rc<Closure>>,
}

impl Callback {
    /// The compiled function, if it is a script function.
    pub(crate) fn closure(&self) -> Option<&Closure> {
        self.closure.as_deref()
    }
}

impl Vm {
    pub(crate) fn callback(&mut self, func: Value, this: Value) -> JsResult<Callback> {
        let Some(o) = func.as_object().filter(|_| self.is_callable(func)) else {
            self.expect_callable(func)?;
            return Ok(Callback { func, this, closure: None });
        };
        let closure = match &self.heap[o].kind {
            Kind::Closure(c) if !c.func.is_class_ctor() => Some(c.clone()),
            _ => None,
        };
        Ok(Callback { func, this, closure })
    }

    /// Calls the function; garbage may be collected meanwhile, so handles kept
    /// by the caller must be protected.
    #[inline]
    pub(crate) fn run_callback(&mut self, cb: &Callback, args: &[Value]) -> JsResult<Value> {
        let Some(c) = &cb.closure else { return self.call_open(cb.func, cb.this, args) };
        let saved = self.sp;
        let base = self.push_args(cb.func, cb.this, args)?;
        let r = match self.push_frame(c.clone(), base, args.len(), saved, ENTRY, Value::UNDEFINED) {
            Ok(()) => self.run_nested(None),
            Err(t) => Err(t),
        };
        self.sp = saved;
        r
    }
}
