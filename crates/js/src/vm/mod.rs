//! The virtual machine: execution state and the embedding interface.

mod access;
mod call;
pub mod coroutine;
mod create;
mod error;
mod iter;
mod module;
mod ops;
pub mod promise;
mod props;
mod proxy;
mod run;

use crate::builtins;
use crate::bytecode::{FuncProto, Source};
use crate::compiler;
use crate::hash::Map;
use crate::heap::{Heap, Marker};
use crate::object::*;
use crate::regexp;
use crate::shape::attr;
use crate::syntax::SyntaxError;
use crate::value::*;
use promise::Job;
pub use promise::PromiseState;
use std::any::Any;
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) use call::Callback;
pub use error::ErrorType;
pub(crate) use module::ModuleRecord;
pub use module::{ImportRequest, ModuleId};
pub use ops::Hint;
pub(crate) use ops::js_pow;

/// Register slots available to script. Untouched parts cost no memory.
const STACK_SLOTS: usize = 1 << 20;
const MAX_FRAMES: usize = 12_000;
/// Limit on script → native → script nesting, which uses the native stack.
const MAX_NATIVE_DEPTH: u32 = 200;
/// Script using more memory than this gets a `RangeError`.
const DEFAULT_MEMORY_LIMIT: usize = if usize::BITS >= 64 { 2 << 30 } else { 512 << 20 };
/// Safe points between checks for interruption.
const POLL_INTERVAL: u32 = 20_000;

pub(crate) const ENTRY: u8 = 1;
pub(crate) const CONSTRUCT: u8 = 2;

pub(crate) struct Frame {
    pub closure: Rc<Closure>,
    /// Stack index of register 0 (`this`); the callee sits just below.
    pub base: u32,
    /// Next instruction.
    pub pc: u32,
    /// Stack index that receives the result.
    pub dst: u32,
    pub argc: u32,
    pub flags: u8,
    pub new_target: Value,
    /// The coroutine object of a running generator or async function.
    pub coroutine: Option<ObjId>,
}

macro_rules! realm {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        /// Intrinsic objects.
        pub struct Realm {
            $($(#[$doc])* pub $name: ObjId,)*
            pub typed_protos: [ObjId; 12],
            pub error_protos: [ObjId; ErrorType::COUNT],
        }
        impl Default for Realm {
            fn default() -> Realm {
                Realm {
                    $($name: ObjId(0),)*
                    typed_protos: [ObjId(0); 12],
                    error_protos: [ObjId(0); ErrorType::COUNT],
                }
            }
        }
        impl Realm {
            fn trace(&self, m: &mut Marker<'_>) {
                $(m.mark(Value::object(self.$name));)*
                for p in self.typed_protos.iter().chain(&self.error_protos) {
                    m.mark(Value::object(*p));
                }
            }
        }
    };
}

realm! {
    global, object_proto, function_proto, array_proto, string_proto, number_proto, boolean_proto, symbol_proto,
    bigint_proto, iterator_proto, async_iterator_proto, array_iterator_proto, map_iterator_proto,
    set_iterator_proto, string_iterator_proto, regexp_iterator_proto, helper_proto, wrap_proto, generator_proto,
    async_generator_proto, async_function_proto, generator_function_proto, async_generator_function_proto,
    promise_proto, promise_ctor, regexp_proto, date_proto, map_proto, set_proto, weak_map_proto, weak_set_proto,
    weak_ref_proto, finalization_proto, array_buffer_proto, data_view_proto, typed_array_proto,
    /// `Array.prototype.values`, also the default array iterator.
    array_values, typed_array_values,
    array_iterator_next, map_entries, map_iterator_next, set_values, set_iterator_next, string_iterator,
    string_iterator_next, regexp_iterator_next, helper_next, generator_next, generator_return, iterator_itself,
    array_ctor, array_to_string, has_instance, date_to_primitive, date_value_of, regexp_exec,
}

impl Realm {
    pub(crate) fn function_has_instance(&self) -> ObjId {
        self.has_instance
    }
}

/// Severity of a console message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogLevel {
    Debug,
    Log,
    Info,
    Warn,
    Error,
}

/// The embedder's side of the engine.
pub trait Host: Any {
    fn as_any(&mut self) -> &mut dyn Any;
    /// Marks the values the host keeps alive unconditionally.
    fn trace(&self, _m: &mut Marker<'_>) {}
    /// Called with host objects that turned out to be reachable, so the host can
    /// mark what they in turn keep alive.
    fn trace_refs(&self, _refs: &[HostRef], _m: &mut Marker<'_>) {}
    /// Called once marking is complete.
    fn after_mark(&mut self, _alive: &dyn Fn(Value) -> bool) {}
    fn console(&mut self, _level: LogLevel, _text: &str) {}
    /// Resolves a module specifier to an absolute name.
    fn resolve_module(&mut self, specifier: &str, _referrer: &str) -> Result<String, String> {
        Ok(specifier.to_owned())
    }
    /// Milliseconds since the Unix epoch.
    fn now(&self) -> f64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
    }
}

/// A host that provides nothing; console output goes to standard output.
pub struct NoHost;

impl Host for NoHost {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }
    fn console(&mut self, _level: LogLevel, text: &str) {
        println!("{text}");
    }
}

type GetHook = fn(&mut Vm, HostRef, PropKey) -> JsResult<Option<Value>>;
type SetHook = fn(&mut Vm, HostRef, PropKey, Value) -> JsResult<bool>;
type DeleteHook = fn(&mut Vm, HostRef, PropKey) -> JsResult<Option<bool>>;
type KeysHook = fn(&mut Vm, HostRef) -> Vec<PropKey>;

/// Behaviour of a class of host objects. The hooks make objects "exotic": they
/// are consulted before ordinary properties.
#[derive(Default, Clone, Copy)]
pub struct HostClass {
    pub name: &'static str,
    pub get: Option<GetHook>,
    /// Returns false to fall back to an ordinary property store.
    pub set: Option<SetHook>,
    pub delete: Option<DeleteHook>,
    pub keys: Option<KeysHook>,
}

/// A value kept alive from outside the engine.
#[derive(Clone)]
pub struct Root(Rc<Cell<Value>>);

impl Root {
    pub fn get(&self) -> Value {
        self.0.get()
    }
    pub fn set(&self, v: Value) {
        self.0.set(v);
    }
}

/// A script-level `let`, `const` or `class` binding.
#[derive(Clone, Copy)]
pub(crate) struct Lexical {
    pub cell: BoxId,
    pub is_const: bool,
}

pub struct Vm {
    pub heap: Heap,
    /// Value bits. Kept as integers so the zeroed allocation stays lazy.
    pub(crate) stack: Box<[u64; STACK_SLOTS]>,
    /// First free stack slot above the running frame (and protected values).
    pub(crate) sp: usize,
    pub(crate) frames: Vec<Frame>,
    pub realm: Realm,
    pub(crate) lexicals: Map<NameKey, Lexical>,
    pub(crate) jobs: VecDeque<Job>,
    pub(crate) running_job: Option<Job>,
    /// Rejected promises nobody has handled yet.
    pub(crate) rejections: Vec<ObjId>,
    /// Exceptions that escaped from jobs.
    pub(crate) uncaught: Vec<Value>,
    /// While non-zero some native code holds unprotected handles.
    gc_blocked: u32,
    native_depth: u32,
    /// `heap.proto_epoch` for which the built-in iterators were found intact.
    pub(crate) iter_epoch: u32,
    pub(crate) symbols: Map<StrId, SymId>,
    roots: Vec<Weak<Cell<Value>>>,
    pub(crate) host_classes: Vec<HostClass>,
    pub host: Box<dyn Host>,
    pub(crate) scratch: regexp::Scratch,
    pub(crate) modules: Vec<ModuleRecord>,
    pub(crate) imports: Vec<ImportRequest>,
    /// `import.meta` objects by module name.
    pub(crate) metas: Vec<(String, Value)>,
    /// Shape of `{}`.
    pub(crate) object_shape: ShapeId,
    pub(crate) next_import: u32,
    interrupt: Arc<AtomicBool>,
    pub(crate) rng: [u64; 2],
    pub(crate) timezone: builtins::date::TimeZone,
    /// Language tag used when script names none.
    pub(crate) locale: String,
    /// Unless zero, collect after every so many safe points, to flush out missing
    /// roots in tests.
    pub gc_stress: u32,
    pub gc_count: u32,
    /// How the last coroutine to run gave up control.
    pub(crate) outcome: coroutine::Outcome,
    /// Kept for `console.count` and friends.
    pub(crate) console: builtins::console::ConsoleState,
    pub(crate) script_count: u32,
    /// Arrays being joined, to cut cycles.
    pub(crate) join_stack: Vec<ObjId>,
    memory_limit: usize,
    ticks: u32,
    /// Recently compiled regular expressions.
    pub(crate) regex_cache: Vec<(Vec<u16>, regexp::Flags, Rc<regexp::Program>)>,
    /// `heap.proto_epoch` for which `RegExp.prototype.exec` was found intact.
    pub(crate) regexp_epoch: u32,
}

impl Vm {
    pub fn new(host: Box<dyn Host>) -> Vm {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x1234_5678_9abc_def1, |d| d.as_nanos() as u64);
        let mut vm = Vm {
            heap: Heap::new(),
            stack: vec![0; STACK_SLOTS].into_boxed_slice().try_into().expect("length is exact"),
            sp: 1,
            frames: Vec::with_capacity(64),
            realm: Realm::default(),
            lexicals: Map::default(),
            jobs: VecDeque::new(),
            running_job: None,
            rejections: Vec::new(),
            uncaught: Vec::new(),
            gc_blocked: 0,
            native_depth: 0,
            iter_epoch: 0,
            symbols: Map::default(),
            roots: Vec::new(),
            host_classes: Vec::new(),
            host,
            scratch: regexp::Scratch::default(),
            modules: Vec::new(),
            imports: Vec::new(),
            metas: Vec::new(),
            object_shape: ShapeId(0),
            next_import: 0,
            interrupt: Arc::new(AtomicBool::new(false)),
            rng: [seed | 1, seed.rotate_left(32) ^ 0x9e37_79b9_7f4a_7c15],
            timezone: builtins::date::TimeZone::system(),
            locale: "en-US".into(),
            gc_stress: 0,
            gc_count: 0,
            outcome: coroutine::Outcome::Returned,
            console: Default::default(),
            script_count: 0,
            join_stack: Vec::new(),
            memory_limit: DEFAULT_MEMORY_LIMIT,
            ticks: 0,
            regex_cache: Vec::new(),
            regexp_epoch: 0,
        };
        builtins::init(&mut vm);
        vm.watch_intrinsics();
        vm
    }

    #[inline(always)]
    pub(crate) fn stack_at(&self, i: usize) -> Value {
        Value::from_bits(self.stack[i])
    }
    #[inline(always)]
    pub(crate) fn stack_set(&mut self, i: usize, v: Value) {
        self.stack[i] = v.bits();
    }

    // ---- keeping values alive ------------------------------------------

    /// Keeps a value alive until the current native function returns. Returns a
    /// slot through which the value can be read and replaced.
    pub fn protect(&mut self, v: Value) -> usize {
        let slot = self.sp;
        self.stack[slot] = v.bits();
        self.sp += 1;
        slot
    }
    /// Lets go of what was protected from this slot on. For code that is not called by
    /// script and so has no end at which that happens by itself.
    pub fn unprotect(&mut self, slot: usize) {
        debug_assert!(slot <= self.sp);
        self.sp = slot;
    }
    pub fn protected(&self, slot: usize) -> Value {
        self.stack_at(slot)
    }
    pub fn set_protected(&mut self, slot: usize, v: Value) {
        self.stack_set(slot, v);
    }
    /// A handle that keeps a value alive for as long as it exists.
    pub fn root(&mut self, v: Value) -> Root {
        let r = Rc::new(Cell::new(v));
        if self.roots.len() >= 64 && self.roots.len().is_power_of_two() {
            self.roots.retain(|r| r.strong_count() > 0);
        }
        self.roots.push(Rc::downgrade(&r));
        Root(r)
    }

    // ---- interruption and garbage collection ---------------------------

    /// A flag that makes running script stop with an uncatchable error when set.
    pub fn interrupt_flag(&self) -> Arc<AtomicBool> {
        self.interrupt.clone()
    }

    /// Uses a flag that exists already, for example since it belongs to several VMs.
    pub fn set_interrupt_flag(&mut self, flag: Arc<AtomicBool>) {
        self.interrupt = flag;
    }

    /// To be called when a script has ended, so that a request to stop it does not affect
    /// the next one.
    pub fn end_interrupt(&mut self) {
        self.interrupt.store(false, Ordering::Relaxed);
    }

    /// Called at a safe point once the budget is used up.
    #[cold]
    pub(crate) fn poll(&mut self) -> JsResult<()> {
        self.heap.budget = if self.gc_stress > 0 { self.gc_stress } else { POLL_INTERVAL };
        if self.interrupt.load(Ordering::Relaxed) {
            return Err(Throw(Value::UNINIT));
        }
        if self.gc_blocked == 0 && (self.gc_stress > 0 || self.heap.allocated > self.heap.threshold) {
            self.collect();
        } else if self.heap.allocated > self.heap.threshold {
            // Blocked: look again soon, but not at every safe point.
            self.heap.threshold += self.heap.threshold / 8;
        }
        self.check_memory()
    }

    fn check_memory(&mut self) -> JsResult<()> {
        if self.heap.live + self.heap.allocated > self.memory_limit {
            return self.range_error("Out of memory");
        }
        Ok(())
    }

    /// Limits how much memory script may use, approximately. Beyond it, script
    /// gets a `RangeError`.
    pub fn set_memory_limit(&mut self, bytes: usize) {
        self.memory_limit = bytes;
    }

    /// To be called now and then by long loops in native code, which would
    /// otherwise notice neither interruption nor exhaustion of memory.
    #[inline]
    pub(crate) fn tick(&mut self) -> JsResult<()> {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks & 0xfff == 0 {
            if self.interrupt.load(Ordering::Relaxed) {
                return Err(Throw(Value::UNINIT));
            }
            return self.check_memory();
        }
        Ok(())
    }

    /// Whether a throw is the interruption signal rather than an exception.
    pub(crate) fn is_interrupt(t: Throw) -> bool {
        t.0.is_uninit()
    }

    /// Asks for a collection at the next safe point.
    pub fn request_gc(&mut self) {
        self.heap.budget = 0;
        self.heap.threshold = 0;
    }

    /// Whether script is running, rather than its embedder.
    pub fn is_running(&self) -> bool {
        !self.frames.is_empty()
    }

    /// Collects if there is reason to; for use between tasks, when no native
    /// code holds handles.
    pub fn collect_if_needed(&mut self) {
        if self.frames.is_empty() && self.gc_blocked == 0 && self.heap.allocated > self.heap.threshold / 2 {
            self.collect();
        }
    }

    /// Runs a full garbage collection. Every live value must be reachable from
    /// the stack, a [`Root`], the host or the realm.
    pub fn collect(&mut self) {
        self.gc_count += 1;
        let Vm { heap, host, .. } = self;
        let mut m = heap.begin_gc();
        for &bits in &self.stack[..self.sp] {
            m.mark(Value::from_bits(bits));
        }
        for f in &self.frames {
            m.mark_closure(&f.closure);
            m.mark(f.new_target);
            if let Some(c) = f.coroutine {
                m.mark(Value::object(c));
            }
        }
        self.realm.trace(&mut m);
        for (k, l) in &self.lexicals {
            m.mark_key(*k);
            m.mark(Value::boxed(l.cell));
        }
        for j in self.jobs.iter().chain(&self.running_job) {
            j.trace(&mut m);
        }
        for &p in &self.rejections {
            m.mark(Value::object(p));
        }
        m.mark_all(&self.uncaught);
        for (k, s) in &self.symbols {
            m.mark_str(*k);
            m.mark(Value::symbol(*s));
        }
        self.roots.retain(|r| match r.upgrade() {
            Some(v) => {
                m.mark(v.get());
                true
            }
            None => false,
        });
        for r in &self.modules {
            r.trace(&mut m);
        }
        for i in &self.imports {
            m.mark(Value::object(i.promise));
        }
        for i in &self.metas {
            m.mark(i.1);
        }
        m.mark_shape(self.object_shape);
        self.console.trace(&mut m);
        host.trace(&mut m);
        loop {
            m.drain();
            let refs = std::mem::take(&mut m.host_refs);
            if !refs.is_empty() {
                host.trace_refs(&refs, &mut m);
                continue;
            }
            if !m.trace_ephemerons() {
                break;
            }
        }
        host.after_mark(&|v| m.is_marked(v));
        let funcs = std::mem::take(&mut m.funcs);
        let weak = m.take_weak();
        let finalized = heap.clear_weak(weak);
        heap.finish_gc(funcs);
        for (callback, held) in finalized {
            self.jobs.push_back(Job::Call { func: callback, arg: held });
        }
        // Entries for collected prototypes may have vanished; caches keyed on the
        // old epoch must not come back to life.
        self.heap.proto_epoch = self.heap.proto_epoch.wrapping_add(1).max(1);
    }

    /// Runs `f` while collections are held off, for code that keeps bare handles.
    pub(crate) fn without_gc<T>(&mut self, f: impl FnOnce(&mut Vm) -> T) -> T {
        self.gc_blocked += 1;
        let r = f(self);
        self.gc_blocked -= 1;
        r
    }

    // ---- running source ------------------------------------------------

    fn syntax_error(&mut self, e: SyntaxError, src: &Source) -> Throw {
        let (line, col) = src.line_col(e.pos);
        let t = self.throw(ErrorType::Syntax, &e.message);
        if let Some(o) = t.0.as_object() {
            let text = format!("SyntaxError: {}\n    at {}:{}:{}", e.message, src.name, line, col);
            let s = self.heap.new_str(&text);
            self.heap.define(o, crate::names::STACK.into(), Value::string(s), attr::HIDDEN);
        }
        t
    }

    /// Compiles and runs a classic script.
    pub fn run_script(&mut self, name: &str, text: &str) -> JsResult<Value> {
        self.run_source(Source::new(name, text), false)
    }

    /// Runs a script and returns its completion value: a promise for it if the
    /// script uses top-level `await`.
    pub fn eval(&mut self, name: &str, text: &str) -> JsResult<Value> {
        self.run_source(Source::new(name, text), true)
    }

    pub(crate) fn run_source(&mut self, src: Source, eval: bool) -> JsResult<Value> {
        self.script_count += 1;
        let src = Rc::new(src);
        match compiler::compile_script(src.clone(), &mut self.heap, eval) {
            Ok(f) => self.run_function(f, Vec::new()),
            Err(e) => Err(self.syntax_error(e, &src)),
        }
    }

    pub(crate) fn run_function(&mut self, func: Rc<FuncProto>, upvals: Vec<Value>) -> JsResult<Value> {
        let f = self.make_closure(func, upvals, Value::UNDEFINED);
        let this = Value::object(self.realm.global);
        self.call_open(Value::object(f), this, &[])
    }

    /// Whether promise jobs are waiting.
    pub fn has_jobs(&self) -> bool {
        !self.jobs.is_empty()
    }

    // ---- embedding helpers ---------------------------------------------

    pub fn global(&self) -> ObjId {
        self.realm.global
    }

    pub fn register_class(&mut self, class: HostClass) -> u16 {
        self.host_classes.push(class);
        self.host_classes.len() as u16 - 1
    }

    pub fn str(&mut self, s: &str) -> Value {
        Value::string(self.heap.new_str(s))
    }
    pub fn new_object(&mut self) -> ObjId {
        let p = self.realm.object_proto;
        self.heap.new_object(Some(p), Kind::Ordinary)
    }
    pub fn new_array(&mut self, items: Vec<Value>) -> Value {
        let p = self.realm.array_proto;
        self.heap.charge(items.capacity() * 8);
        Value::object(self.heap.new_object(Some(p), Kind::Array(items)))
    }
    pub fn new_host_object(&mut self, proto: ObjId, r: HostRef) -> ObjId {
        let class = self.host_classes[r.class as usize];
        if class.get.is_some() || class.set.is_some() {
            let shape = self.heap.exotic_shape(Some(proto));
            return self.heap.alloc(Object::new(shape, Kind::Host(r)));
        }
        self.heap.new_object(Some(proto), Kind::Host(r))
    }
    pub fn host_ref(&self, v: Value) -> Option<HostRef> {
        match self.heap[v.as_object()?].kind {
            Kind::Host(h) => Some(h),
            _ => None,
        }
    }

    /// Creates a native function object.
    pub fn native(&mut self, name: &str, len: u8, func: NativeFn) -> ObjId {
        self.native_fn(name, len, func, false)
    }
    pub(crate) fn native_fn(&mut self, name: &str, len: u8, func: NativeFn, ctor: bool) -> ObjId {
        let name = self.heap.intern_str(name);
        let p = self.realm.function_proto;
        let o = self.heap.new_object(Some(p), Kind::Native(Native { func, name, len, ctor }));
        self.heap[o].flags |= flag::LAZY_FN;
        o
    }
    /// A native function that carries script values with it.
    pub fn native_closure(&mut self, name: &str, len: u8, func: NativeFn, captures: Vec<Value>) -> Value {
        let name = self.heap.intern_str(name);
        let native = Native { func, name, len, ctor: false };
        let p = self.realm.function_proto;
        let o = self.heap.new_object(Some(p), Kind::NativeClosure(Box::new(NativeClosure { native, captures })));
        self.heap[o].flags |= flag::LAZY_FN;
        self.heap.charge(96);
        Value::object(o)
    }
    /// Values captured by the native closure being called.
    pub fn captured(&self, args: Args, i: usize) -> Value {
        match args.callee(self).as_object().map(|o| &self.heap[o].kind) {
            Some(Kind::NativeClosure(n)) => n.captures.get(i).copied().unwrap_or(Value::UNDEFINED),
            _ => Value::UNDEFINED,
        }
    }
    pub fn set_captured(&mut self, args: Args, i: usize, v: Value) {
        if let Some(o) = args.callee(self).as_object() {
            if let Kind::NativeClosure(n) = &mut self.heap[o].kind {
                n.captures[i] = v;
            }
        }
    }
    /// A function backed by a Rust closure.
    pub fn host_fn(&mut self, name: &str, f: impl Fn(&mut Vm, Args) -> JsResult<Value> + 'static) -> Value {
        let name = self.heap.intern_str(name);
        let p = self.realm.function_proto;
        let o = self.heap.new_object(Some(p), Kind::HostFn(Rc::new(HostFn { name, func: Box::new(f) })));
        self.heap[o].flags |= flag::LAZY_FN;
        Value::object(o)
    }

    /// Defines methods (writable, configurable, not enumerable) on an object.
    pub fn methods(&mut self, target: ObjId, list: &[(&str, u8, NativeFn)]) {
        for &(name, len, f) in list {
            let o = self.native(name, len, f);
            let key = self.heap.key(name);
            self.heap.define(target, key, Value::object(o), attr::HIDDEN);
        }
    }
    /// Defines an accessor property.
    pub fn accessor(&mut self, target: ObjId, name: &str, get: NativeFn, set: Option<NativeFn>, attrs: u8) {
        let key = self.heap.key(name);
        self.accessor_key(target, key, name, get, set, attrs);
    }
    pub(crate) fn accessor_key(
        &mut self,
        target: ObjId,
        key: PropKey,
        name: &str,
        get: NativeFn,
        set: Option<NativeFn>,
        attrs: u8,
    ) {
        let g = Value::object(self.native(&format!("get {name}"), 0, get));
        let s = match set {
            Some(s) => Value::object(self.native(&format!("set {name}"), 1, s)),
            None => Value::UNDEFINED,
        };
        let pair = self.accessor_pair(g, s);
        self.heap.define(target, key, pair, (attrs & !attr::W) | attr::ACCESSOR);
    }
    /// An accessor property whose functions share a value, to be had by
    /// [`Self::captured`].
    pub fn accessor_with(
        &mut self,
        target: ObjId,
        name: &str,
        get: NativeFn,
        set: Option<NativeFn>,
        data: Value,
        attrs: u8,
    ) {
        let g = self.native_closure(&format!("get {name}"), 0, get, vec![data]);
        let s = match set {
            Some(s) => self.native_closure(&format!("set {name}"), 1, s, vec![data]),
            None => Value::UNDEFINED,
        };
        let pair = self.accessor_pair(g, s);
        let key = self.heap.key(name);
        self.heap.define(target, key, pair, (attrs & !attr::W) | attr::ACCESSOR);
    }
    pub(crate) fn accessor_pair(&mut self, get: Value, set: Value) -> Value {
        Value::object(self.heap.new_object(None, Kind::Accessor { get, set }))
    }
    /// Defines a hidden constant such as `Symbol.toStringTag`.
    pub fn tag(&mut self, target: ObjId, tag: &str) {
        let s = self.str(tag);
        self.heap.define(target, crate::names::sym::TO_STRING_TAG.into(), s, attr::C);
    }

    /// Creates a constructor function linked to a prototype and installs it on
    /// the global object.
    pub fn constructor(&mut self, name: &str, len: u8, func: NativeFn, proto: ObjId) -> ObjId {
        let c = self.native_fn(name, len, func, true);
        self.heap.define(c, crate::names::PROTOTYPE.into(), Value::object(proto), 0);
        self.heap.define(proto, crate::names::CONSTRUCTOR.into(), Value::object(c), attr::HIDDEN);
        let g = self.realm.global;
        let key = self.heap.key(name);
        self.heap.define(g, key, Value::object(c), attr::HIDDEN);
        c
    }

    /// Defines a global function implemented by the host.
    pub fn set_global_fn(&mut self, name: &str, len: u8, func: NativeFn) {
        let f = self.native(name, len, func);
        self.set_global(name, Value::object(f));
    }
    pub fn set_global(&mut self, name: &str, v: Value) {
        let g = self.realm.global;
        let key = self.heap.key(name);
        self.heap.define(g, key, v, attr::HIDDEN);
    }

    pub fn set_timezone(&mut self, tz: builtins::date::TimeZone) {
        self.timezone = tz;
    }
    /// The time of day where the user is, in milliseconds as if it were that of UTC.
    pub fn local_now(&self) -> f64 {
        let now = self.host.now();
        now + self.timezone.offset(now)
    }
    /// Sets the locale used when script names none, such as `en-US`.
    pub fn set_locale(&mut self, tag: &str) {
        self.locale = tag.to_owned();
    }
}
