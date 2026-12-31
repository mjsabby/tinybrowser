//! Object representation: every kind of heap object the engine knows.

use crate::bytecode::FuncProto;
use crate::ordered::{Cursor, OrderedMap};
use crate::regexp;
use crate::value::{BoxId, JsResult, NameKey, ObjId, ShapeId, StrId, Value};
use crate::vm::Vm;
use crate::vm::coroutine::Coroutine;
use crate::vm::promise::PromiseData;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Arguments of a native call. They live on the VM stack, where the collector
/// can see them; this is just a window descriptor.
#[derive(Clone, Copy)]
pub struct Args {
    /// Stack index of `this`; the callee sits just below, arguments just above.
    pub(crate) base: u32,
    pub(crate) argc: u32,
    pub(crate) new_target: Value,
}

impl Args {
    #[inline]
    pub fn this(&self, vm: &Vm) -> Value {
        vm.stack_at(self.base as usize)
    }
    /// Argument `i`, or `undefined` when fewer were passed.
    #[inline]
    pub fn get(&self, vm: &Vm, i: usize) -> Value {
        if i < self.argc as usize { vm.stack_at(self.base as usize + 1 + i) } else { Value::UNDEFINED }
    }
    #[inline]
    pub fn len(&self) -> usize {
        self.argc as usize
    }
    pub fn is_empty(&self) -> bool {
        self.argc == 0
    }
    pub fn callee(&self, vm: &Vm) -> Value {
        vm.stack_at(self.base as usize - 1)
    }
    /// `new.target`; `undefined` for plain calls.
    pub fn new_target(&self) -> Value {
        self.new_target
    }
    pub fn is_construct(&self) -> bool {
        !self.new_target.is_undefined()
    }
    /// Copies the arguments from index `from` on.
    pub fn collect(&self, vm: &Vm, from: usize) -> Vec<Value> {
        (from..self.len()).map(|i| self.get(vm, i)).collect()
    }
}

pub type NativeFn = fn(&mut Vm, Args) -> JsResult<Value>;

#[derive(Clone, Copy)]
pub struct Native {
    pub func: NativeFn,
    pub name: StrId,
    pub len: u8,
    pub ctor: bool,
}

/// A native function carrying script values (promise resolvers and the like).
pub struct NativeClosure {
    pub native: Native,
    pub captures: Vec<Value>,
}

/// A function supplied by the embedder as a Rust closure.
pub struct HostFn {
    pub name: StrId,
    pub func: Box<dyn Fn(&mut Vm, Args) -> JsResult<Value>>,
}

/// A compiled function together with its captured variables.
pub struct Closure {
    pub func: Rc<FuncProto>,
    /// Captured variables: values for never-reassigned bindings, boxes otherwise.
    pub upvals: Box<[Value]>,
    /// Arrow functions: the enclosing `this` (a box inside derived constructors).
    pub this_val: Value,
    /// Methods: the object `super` lookups start above.
    pub home: Cell<Value>,
    /// Class constructors: the closure that initialises instance fields.
    pub fields: Cell<Value>,
}

pub struct Bound {
    pub target: Value,
    pub this_val: Value,
    pub args: Vec<Value>,
}

pub struct ProxyData {
    /// `null` once revoked.
    pub target: Value,
    pub handler: Value,
    pub callable: bool,
    pub ctor: bool,
}

/// Integer-keyed properties of ordinary objects.
#[derive(Default)]
pub struct Elements {
    pub dense: Vec<Value>,
    pub sparse: BTreeMap<u32, Value>,
    /// Attributes of elements that are not plain data properties.
    pub attrs: BTreeMap<u32, u8>,
}

/// Whether elements should still be next to each other if one is added at `i`, with a gap
/// before it: there must not be too many holes.
pub fn is_worth_it(dense: &[Value], i: usize) -> bool {
    i < 1 << 16 || dense.iter().filter(|v| !v.is_hole()).count() >= i / 8
}

impl Elements {
    pub fn get(&self, i: u32) -> Option<Value> {
        match self.dense.get(i as usize) {
            Some(v) if !v.is_hole() => Some(*v),
            Some(_) => None,
            None => self.sparse.get(&i).copied(),
        }
    }
    pub fn set(&mut self, i: u32, v: Value) {
        let n = self.dense.len();
        if (i as usize) < n {
            self.dense[i as usize] = v;
        } else if i as usize == n {
            self.dense.push(v);
            while let Some(v) = self.sparse.remove(&(self.dense.len() as u32)) {
                self.dense.push(v);
            }
        } else if self.sparse.is_empty() && i as usize <= n * 2 + 8 && is_worth_it(&self.dense, i as usize) {
            self.dense.resize(i as usize, Value::HOLE);
            self.dense.push(v);
        } else {
            self.sparse.insert(i, v);
        }
    }
    pub fn remove(&mut self, i: u32) {
        if (i as usize) < self.dense.len() {
            self.dense[i as usize] = Value::HOLE;
        } else {
            self.sparse.remove(&i);
        }
        self.attrs.remove(&i);
    }
    pub fn iter(&self) -> impl Iterator<Item = (u32, Value)> + '_ {
        let dense = self.dense.iter().enumerate().filter(|(_, v)| !v.is_hole()).map(|(i, v)| (i as u32, *v));
        dense.chain(self.sparse.iter().map(|(k, v)| (*k, *v)))
    }
}

/// An array too sparse, or with elements too peculiar, to store densely.
#[derive(Default)]
pub struct SparseArray {
    pub length: u32,
    pub items: BTreeMap<u32, Value>,
    /// Attributes of elements that are not plain data properties.
    pub attrs: BTreeMap<u32, u8>,
    /// `length` is read-only.
    pub fixed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum ElemType {
    I8,
    U8,
    U8Clamped,
    I16,
    U16,
    I32,
    U32,
    F16,
    F32,
    F64,
    I64,
    U64,
}

impl ElemType {
    pub const ALL: [ElemType; 12] = [
        ElemType::I8,
        ElemType::U8,
        ElemType::U8Clamped,
        ElemType::I16,
        ElemType::U16,
        ElemType::I32,
        ElemType::U32,
        ElemType::F16,
        ElemType::F32,
        ElemType::F64,
        ElemType::I64,
        ElemType::U64,
    ];
    #[inline]
    pub fn size(self) -> usize {
        match self {
            ElemType::I8 | ElemType::U8 | ElemType::U8Clamped => 1,
            ElemType::I16 | ElemType::U16 | ElemType::F16 => 2,
            ElemType::I32 | ElemType::U32 | ElemType::F32 => 4,
            ElemType::F64 | ElemType::I64 | ElemType::U64 => 8,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            ElemType::I8 => "Int8Array",
            ElemType::U8 => "Uint8Array",
            ElemType::U8Clamped => "Uint8ClampedArray",
            ElemType::I16 => "Int16Array",
            ElemType::U16 => "Uint16Array",
            ElemType::I32 => "Int32Array",
            ElemType::U32 => "Uint32Array",
            ElemType::F16 => "Float16Array",
            ElemType::F32 => "Float32Array",
            ElemType::F64 => "Float64Array",
            ElemType::I64 => "BigInt64Array",
            ElemType::U64 => "BigUint64Array",
        }
    }
    pub fn is_bigint(self) -> bool {
        matches!(self, ElemType::I64 | ElemType::U64)
    }
}

/// A view onto an ArrayBuffer: a typed array, or (with `U8`) a DataView.
#[derive(Clone, Copy)]
pub struct TypedArray {
    pub buffer: ObjId,
    pub offset: u32,
    pub length: u32,
    pub ty: ElemType,
}

pub struct RegExpData {
    pub source: StrId,
    pub flags: regexp::Flags,
    pub program: Rc<regexp::Program>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IterKind {
    Keys,
    Values,
    Entries,
}

/// State of the built-in iterator objects.
pub enum IterState {
    Array {
        target: Value,
        index: u32,
        kind: IterKind,
    },
    Map {
        target: ObjId,
        cursor: Cursor,
        kind: IterKind,
        done: bool,
    },
    Set {
        target: ObjId,
        cursor: Cursor,
        kind: IterKind,
        done: bool,
    },
    String {
        string: StrId,
        pos: u32,
    },
    RegExpMatches {
        regexp: Value,
        string: StrId,
        global: bool,
        unicode: bool,
        done: bool,
    },
    /// `Iterator.prototype.map` and friends.
    Helper(Helper),
    /// `Iterator.from` around a foreign iterator.
    Wrap {
        iter: Value,
        next: Value,
    },
    Exhausted,
}

pub struct Helper {
    pub op: HelperOp,
    pub iter: Value,
    pub next: Value,
    pub func: Value,
    pub remaining: f64,
    pub counter: f64,
    /// The inner iterator of an in-progress `flatMap` / `concat`.
    pub inner: Option<(Value, Value)>,
    pub started: bool,
    pub running: bool,
    pub done: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HelperOp {
    Map,
    Filter,
    Take,
    Drop,
    FlatMap,
}

/// The exotic object behind `import * as ns`.
pub struct Namespace {
    /// Export names sorted by code unit order, with the box holding each binding.
    pub exports: Vec<(StrId, BoxId)>,
}

/// Something owned by the embedder. `class` indexes `Vm::host_classes`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HostRef {
    pub class: u16,
    pub tag: u16,
    pub id: u32,
}

pub struct WeakEntry {
    pub target: Value,
    pub held: Value,
    pub token: Value,
}

pub enum Kind {
    /// An unused arena slot.
    Free,
    Ordinary,
    /// An ordinary object that has integer-keyed properties.
    Indexed(Box<Elements>),
    Array(Vec<Value>),
    SparseArray(Box<SparseArray>),
    Arguments(Vec<Value>),
    Closure(Rc<Closure>),
    Native(Native),
    NativeClosure(Box<NativeClosure>),
    HostFn(Rc<HostFn>),
    Bound(Box<Bound>),
    Error,
    /// Wrapper object around a primitive.
    Primitive(Value),
    Date(f64),
    RegExp(Box<RegExpData>),
    Map(Box<OrderedMap>),
    Set(Box<OrderedMap>),
    WeakMap(Box<OrderedMap>),
    WeakSet(Box<OrderedMap>),
    WeakRef(Value),
    FinalizationRegistry(Box<(Value, Vec<WeakEntry>)>),
    ArrayBuffer(Vec<u8>),
    TypedArray(TypedArray),
    DataView(TypedArray),
    Promise(Box<PromiseData>),
    Proxy(Box<ProxyData>),
    Coroutine(Box<Coroutine>),
    Iter(Box<IterState>),
    Namespace(Box<Namespace>),
    /// Getter/setter pair stored in the slot of an accessor property. Internal.
    Accessor {
        get: Value,
        set: Value,
    },
    Host(HostRef),
    /// `Intl.NumberFormat` and the like.
    Intl(Rc<crate::builtins::IntlService>),
}

/// Object flag bits.
pub mod flag {
    pub const EXTENSIBLE: u8 = 1;
    /// Integer-keyed elements are read-only and permanent.
    pub const FROZEN: u8 = 2;
    /// Integer-keyed elements are permanent.
    pub const SEALED: u8 = 4;
    /// Used as a prototype; shape changes invalidate inline caches.
    pub const IS_PROTO: u8 = 8;
    /// A function whose `name` / `length` / `prototype` do not exist as slots yet.
    pub const LAZY_FN: u8 = 16;
    /// A detached ArrayBuffer.
    pub const DETACHED: u8 = 32;
    /// A built-in prototype with methods that shortcuts rely on: new values count as changes.
    pub const WATCHED: u8 = 64;
}

pub struct Object {
    pub shape: ShapeId,
    pub flags: u8,
    pub slots: Vec<Value>,
    pub kind: Kind,
}

impl Default for Object {
    fn default() -> Self {
        Object { shape: ShapeId(0), flags: 0, slots: Vec::new(), kind: Kind::Free }
    }
}

impl Object {
    pub fn new(shape: ShapeId, kind: Kind) -> Object {
        Object { shape, flags: flag::EXTENSIBLE, slots: Vec::new(), kind }
    }
    #[inline]
    pub fn has(&self, f: u8) -> bool {
        self.flags & f != 0
    }
    pub fn is_callable(&self) -> bool {
        match &self.kind {
            Kind::Closure(_) | Kind::Native(_) | Kind::NativeClosure(_) | Kind::HostFn(_) | Kind::Bound(_) => true,
            Kind::Proxy(p) => p.callable,
            _ => false,
        }
    }
    /// Approximate heap footprint beyond the arena slot itself.
    pub(crate) fn byte_size(&self) -> usize {
        self.slots.capacity() * 8
            + match &self.kind {
                Kind::Array(v) | Kind::Arguments(v) => v.capacity() * 8,
                Kind::Indexed(e) => e.dense.capacity() * 8 + e.sparse.len() * 24,
                Kind::SparseArray(s) => s.items.len() * 24,
                Kind::ArrayBuffer(b) => b.capacity(),
                Kind::Map(m) | Kind::Set(m) | Kind::WeakMap(m) | Kind::WeakSet(m) => m.byte_size(),
                Kind::Coroutine(c) => c.regs.capacity() * 8 + 128,
                Kind::Promise(_) | Kind::Closure(_) | Kind::Iter(_) => 64,
                _ => 0,
            }
    }
}

/// An own property as found on an object.
#[derive(Clone, Copy, Debug)]
pub struct OwnProp {
    /// The value, or the internal accessor pair for accessor properties.
    pub value: Value,
    pub attrs: u8,
}

/// A property descriptor, with absent fields distinguished.
#[derive(Clone, Copy, Default, Debug)]
pub struct Descriptor {
    pub value: Option<Value>,
    pub get: Option<Value>,
    pub set: Option<Value>,
    pub writable: Option<bool>,
    pub enumerable: Option<bool>,
    pub configurable: Option<bool>,
}

impl Descriptor {
    pub fn data(value: Value, attrs: u8) -> Descriptor {
        use crate::shape::attr;
        Descriptor {
            value: Some(value),
            writable: Some(attrs & attr::W != 0),
            enumerable: Some(attrs & attr::E != 0),
            configurable: Some(attrs & attr::C != 0),
            ..Descriptor::default()
        }
    }
    pub fn is_accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }
    pub fn is_data(&self) -> bool {
        self.value.is_some() || self.writable.is_some()
    }
}

/// Inline cache for one property access site.
pub struct PropCache {
    pub key: NameKey,
    /// Shape the cache is valid for; `EMPTY` when unset.
    pub shape: Cell<u32>,
    pub slot: Cell<u32>,
    /// Object holding the property, or `EMPTY` for the receiver itself.
    pub holder: Cell<u32>,
    /// `Heap::proto_epoch` when a prototype hit (or added property) was cached.
    pub epoch: Cell<u32>,
    /// For stores that add a property: the resulting shape.
    pub next_shape: Cell<u32>,
}

impl PropCache {
    pub const EMPTY: u32 = u32::MAX;

    pub fn new(key: NameKey) -> PropCache {
        PropCache {
            key,
            shape: Cell::new(Self::EMPTY),
            slot: Cell::new(0),
            holder: Cell::new(Self::EMPTY),
            epoch: Cell::new(0),
            next_shape: Cell::new(Self::EMPTY),
        }
    }
    pub fn reset(&self) {
        self.shape.set(Self::EMPTY);
        self.next_shape.set(Self::EMPTY);
        self.holder.set(Self::EMPTY);
    }
}
