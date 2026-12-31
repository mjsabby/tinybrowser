//! The garbage-collected heap.
//!
//! Every heap type lives in its own arena and is referred to by index. The
//! collector is a stop-the-world mark-sweep that only ever runs at interpreter
//! safe points, so native code may hold bare handles between calls into script.

use crate::bigint::BigInt;
use crate::bytecode::FuncProto;
use crate::hash::Map;
use crate::names;
use crate::object::{
    Closure, ElemType, Elements, HostRef, IterState, Kind, Object, OwnProp, SparseArray, TypedArray, flag, is_worth_it,
};
use crate::shape::{AddResult, Prop, Shape, attr};
use crate::string::{self, IndexCache, JsStr, StrBuf, StrData, StrView};
use crate::value::*;
use std::ops::{Index, IndexMut};
use std::rc::Rc;

const FREE: u8 = 0;
const WHITE: u8 = 1;
const BLACK: u8 = 2;

/// Arrays longer than this with little content switch to sparse storage.
const DENSE_GAP_LIMIT: usize = 1 << 25;

pub(crate) struct Arena<T> {
    pub(crate) items: Vec<T>,
    state: Vec<u8>,
    free: Vec<u32>,
}

impl<T: Default> Arena<T> {
    fn new() -> Self {
        Arena { items: Vec::new(), state: Vec::new(), free: Vec::new() }
    }
    #[inline]
    fn alloc(&mut self, v: T) -> u32 {
        if let Some(i) = self.free.pop() {
            self.items[i as usize] = v;
            self.state[i as usize] = WHITE;
            return i;
        }
        let i = self.items.len() as u32;
        self.items.push(v);
        self.state.push(WHITE);
        i
    }
    fn release(&mut self, i: u32) {
        self.items[i as usize] = T::default();
        self.state[i as usize] = FREE;
        self.free.push(i);
    }
    /// Frees unmarked items and resets marks. Returns the number still alive.
    fn sweep(&mut self) -> usize {
        self.free.clear();
        let mut live = 0;
        for i in (0..self.items.len()).rev() {
            match self.state[i] {
                BLACK => {
                    self.state[i] = WHITE;
                    live += 1;
                }
                WHITE => {
                    self.items[i] = T::default();
                    self.state[i] = FREE;
                    self.free.push(i as u32);
                }
                _ => self.free.push(i as u32),
            }
        }
        live
    }
}

#[derive(Default, Clone)]
pub struct SymbolData {
    pub description: Option<StrId>,
    /// A `#private` name; invisible to reflection.
    pub private: bool,
    /// Created by `Symbol.for`.
    pub registered: bool,
}

pub struct Heap {
    pub(crate) objects: Arena<Object>,
    pub(crate) strings: Arena<JsStr>,
    pub(crate) symbols: Arena<SymbolData>,
    pub(crate) bigints: Arena<BigInt>,
    pub(crate) boxes: Arena<Value>,
    pub(crate) shapes: Arena<Shape>,
    /// Interned strings, open addressing; entries are handle + 1.
    interned: Vec<u32>,
    interned_count: usize,
    chars: Vec<StrId>,
    roots: Map<Option<ObjId>, ShapeId>,
    exotic_roots: Map<Option<ObjId>, ShapeId>,
    /// Bumped whenever an object used as a prototype changes shape.
    pub(crate) proto_epoch: u32,
    /// Bytes allocated since the last collection, roughly.
    pub(crate) allocated: usize,
    /// Bytes in use after the last collection.
    pub(crate) live: usize,
    pub(crate) threshold: usize,
    /// Countdown to the next interpreter poll; allocation pressure zeroes it.
    pub(crate) budget: u32,
    gc_epoch: u32,
    pub(crate) protos: LazyProtos,
}

/// Prototypes the heap needs to materialise function `prototype` objects.
#[derive(Default, Clone, Copy)]
pub(crate) struct LazyProtos {
    pub object: Option<ObjId>,
    pub generator: Option<ObjId>,
    pub async_generator: Option<ObjId>,
}

impl Index<ObjId> for Heap {
    type Output = Object;
    #[inline(always)]
    fn index(&self, i: ObjId) -> &Object {
        &self.objects.items[i.idx()]
    }
}
impl IndexMut<ObjId> for Heap {
    #[inline(always)]
    fn index_mut(&mut self, i: ObjId) -> &mut Object {
        &mut self.objects.items[i.idx()]
    }
}
impl Index<StrId> for Heap {
    type Output = JsStr;
    #[inline(always)]
    fn index(&self, i: StrId) -> &JsStr {
        &self.strings.items[i.idx()]
    }
}
impl Index<BigId> for Heap {
    type Output = BigInt;
    fn index(&self, i: BigId) -> &BigInt {
        &self.bigints.items[i.idx()]
    }
}
impl Index<SymId> for Heap {
    type Output = SymbolData;
    fn index(&self, i: SymId) -> &SymbolData {
        &self.symbols.items[i.idx()]
    }
}
impl Index<ShapeId> for Heap {
    type Output = Shape;
    #[inline(always)]
    fn index(&self, i: ShapeId) -> &Shape {
        &self.shapes.items[i.idx()]
    }
}
impl Index<BoxId> for Heap {
    type Output = Value;
    #[inline(always)]
    fn index(&self, i: BoxId) -> &Value {
        &self.boxes.items[i.idx()]
    }
}
impl IndexMut<BoxId> for Heap {
    #[inline(always)]
    fn index_mut(&mut self, i: BoxId) -> &mut Value {
        &mut self.boxes.items[i.idx()]
    }
}

pub(crate) const MIN_THRESHOLD: usize = 32 << 20;

impl Heap {
    pub(crate) fn new() -> Heap {
        let mut h = Heap {
            objects: Arena::new(),
            strings: Arena::new(),
            symbols: Arena::new(),
            bigints: Arena::new(),
            boxes: Arena::new(),
            shapes: Arena::new(),
            interned: vec![0; 4096],
            interned_count: 0,
            chars: Vec::new(),
            roots: Map::default(),
            exotic_roots: Map::default(),
            proto_epoch: 1,
            allocated: 0,
            live: 0,
            threshold: MIN_THRESHOLD,
            budget: 1000,
            gc_epoch: 1,
            protos: LazyProtos::default(),
        };
        for (i, s) in names::STRINGS.iter().enumerate() {
            let id = h.intern_str(s);
            debug_assert_eq!(id.idx(), i, "duplicate well-known name {s:?}");
        }
        for s in names::SYMBOLS {
            let description = Some(h.intern_str(s));
            h.symbols.alloc(SymbolData { description, ..SymbolData::default() });
        }
        h.chars = (0..=255u8)
            .map(|c| {
                let id = h.strings.alloc(JsStr::new(StrData::latin1(&[c])));
                h.intern(StrId(id))
            })
            .collect();
        h
    }

    #[inline]
    pub fn charge(&mut self, bytes: usize) {
        self.allocated += bytes;
        if self.allocated > self.threshold {
            self.budget = 1;
        }
    }

    // ---- strings -------------------------------------------------------

    #[inline]
    pub(crate) fn alloc_str(&mut self, data: StrData) -> StrId {
        let s = JsStr::new(data);
        self.charge(48 + s.byte_size());
        StrId(self.strings.alloc(s))
    }
    pub fn new_str(&mut self, s: &str) -> StrId {
        match s.len() {
            0 => names::EMPTY,
            1 => self.chars[s.as_bytes()[0] as usize],
            _ => self.alloc_str(string::utf8_data(s)),
        }
    }
    pub(crate) fn str_from_buf(&mut self, b: StrBuf) -> StrId {
        if b.len() < 2 {
            return self.str_from_view_owned(b.view());
        }
        self.alloc_str(b.into_data())
    }
    /// Copies a view that does not borrow from the heap.
    pub(crate) fn str_from_view_owned(&mut self, v: StrView<'_>) -> StrId {
        match v.len() {
            0 => names::EMPTY,
            1 if v.at(0) < 256 => self.chars[v.at(0) as usize],
            _ => self.alloc_str(string::view_data(v)),
        }
    }
    pub(crate) fn str_from_unit(&mut self, u: u16) -> StrId {
        if u < 256 { self.chars[u as usize] } else { self.alloc_str(StrData::Wide(Box::new([u]))) }
    }
    /// A substring as a fresh string.
    pub(crate) fn substr(&mut self, id: StrId, from: usize, to: usize) -> StrId {
        self.flatten(id);
        let v = self[id].view();
        if from == 0 && to == v.len() {
            return id;
        }
        match to.saturating_sub(from) {
            0 => names::EMPTY,
            1 => {
                let u = v.at(from);
                self.str_from_unit(u)
            }
            _ => {
                let data = string::view_data(v.slice(from, to));
                self.alloc_str(data)
            }
        }
    }
    /// Contents of a string, flattening it first if necessary.
    pub fn view(&mut self, id: StrId) -> StrView<'_> {
        self.flatten(id);
        self[id].view()
    }
    pub fn str_to_rust(&mut self, id: StrId) -> String {
        self.view(id).to_rust()
    }
    pub(crate) fn concat(&mut self, a: StrId, b: StrId) -> Option<StrId> {
        let (la, lb) = (self[a].len(), self[b].len());
        if la == 0 {
            return Some(b);
        }
        if lb == 0 {
            return Some(a);
        }
        let len = la + lb;
        if len > string::MAX_LEN {
            return None;
        }
        if len < 24 {
            self.flatten(a);
            self.flatten(b);
            if let (StrView::Latin1(x), StrView::Latin1(y)) = (self[a].view(), self[b].view()) {
                let short = StrData::short_of_two(x, y);
                let data = short.unwrap_or_else(|| StrData::Latin1([x, y].concat().into_boxed_slice()));
                return Some(self.alloc_str(data));
            }
        }
        let wide = |s: &JsStr| match &s.data {
            StrData::Latin1(_) | StrData::Short { .. } => false,
            StrData::Wide(_) => true,
            StrData::Rope { wide, .. } => *wide,
        };
        let wide = wide(&self[a]) || wide(&self[b]);
        Some(self.alloc_str(StrData::Rope { left: a, right: b, len: len as u32, wide }))
    }
    #[inline]
    pub fn flatten(&mut self, id: StrId) {
        if let StrData::Rope { len, wide, .. } = self[id].data {
            self.flatten_rope(id, len as usize, wide);
        }
    }
    #[cold]
    fn flatten_rope(&mut self, id: StrId, len: usize, wide: bool) {
        let mut stack = vec![id];
        let mut end = len;
        // Fill from the right: string building makes ropes that lean left, which
        // keeps the explicit stack shallow.
        let data = if wide {
            let mut out = vec![0u16; len];
            while let Some(s) = stack.pop() {
                match &self[s].data {
                    StrData::Rope { left, right, .. } => stack.extend([*left, *right]),
                    StrData::Wide(w) => {
                        end -= w.len();
                        out[end..end + w.len()].copy_from_slice(w);
                    }
                    _ => {
                        let v = self[s].view();
                        end -= v.len();
                        for (d, c) in out[end..].iter_mut().zip(v.units()) {
                            *d = c;
                        }
                    }
                }
            }
            self.charge(len * 2);
            StrData::Wide(out.into_boxed_slice())
        } else {
            let mut out = vec![0u8; len];
            while let Some(s) = stack.pop() {
                match &self[s].data {
                    StrData::Rope { left, right, .. } => stack.extend([*left, *right]),
                    _ => {
                        let StrView::Latin1(b) = self[s].view() else { unreachable!("wide leaf in narrow rope") };
                        end -= b.len();
                        out[end..end + b.len()].copy_from_slice(b);
                    }
                }
            }
            self.charge(len);
            StrData::from_latin1(out)
        };
        self.strings.items[id.idx()].data = data;
    }

    fn hash_of(&mut self, id: StrId) -> u32 {
        self.flatten(id);
        let s = &mut self.strings.items[id.idx()];
        if s.hash == 0 {
            s.hash = string::hash_view(s.view());
        }
        s.hash
    }
    fn probe(&self, hash: u32, v: StrView<'_>) -> Result<StrId, usize> {
        let mask = self.interned.len() - 1;
        let mut i = hash as usize & mask;
        loop {
            match self.interned[i] {
                0 => return Err(i),
                n => {
                    let id = StrId(n - 1);
                    let s = &self[id];
                    if s.hash == hash && s.view() == v {
                        return Ok(id);
                    }
                }
            }
            i = (i + 1) & mask;
        }
    }
    fn insert_interned(&mut self, id: StrId, slot: usize) {
        self.strings.items[id.idx()].atom = id.0;
        self.interned[slot] = id.0 + 1;
        self.interned_count += 1;
        if self.interned_count * 2 > self.interned.len() {
            let cap = self.interned.len() * 2;
            self.rebuild_interned(cap, |_| true);
        }
    }
    fn rebuild_interned(&mut self, cap: usize, keep: impl Fn(StrId) -> bool) {
        let old = std::mem::replace(&mut self.interned, vec![0; cap]);
        self.interned_count = 0;
        for n in old.into_iter().filter(|&n| n != 0 && keep(StrId(n - 1))) {
            let mut i = self[StrId(n - 1)].hash as usize & (cap - 1);
            while self.interned[i] != 0 {
                i = (i + 1) & (cap - 1);
            }
            self.interned[i] = n;
            self.interned_count += 1;
        }
    }
    /// The unique string with these contents.
    #[inline]
    pub fn intern(&mut self, id: StrId) -> StrId {
        if let Some(a) = self[id].atom() {
            return a;
        }
        let hash = self.hash_of(id);
        match self.probe(hash, self[id].view()) {
            Ok(found) => {
                self.strings.items[id.idx()].atom = found.0;
                found
            }
            Err(slot) => {
                self.insert_interned(id, slot);
                id
            }
        }
    }
    pub fn intern_str(&mut self, s: &str) -> StrId {
        if s.is_ascii() {
            return self.intern_view(StrView::Latin1(s.as_bytes()));
        }
        let id = StrId(self.strings.alloc(JsStr::new(string::utf8_data(s))));
        self.intern(id)
    }
    /// Interns contents that do not borrow from the heap. `v` must be canonical.
    pub(crate) fn intern_view(&mut self, v: StrView<'_>) -> StrId {
        let hash = string::hash_view(v);
        match self.probe(hash, v) {
            Ok(id) => id,
            Err(slot) => {
                let id = self.alloc_str(string::view_data(v));
                self.strings.items[id.idx()].hash = hash;
                self.insert_interned(id, slot);
                id
            }
        }
    }
    /// Converts a string to a property key, recognising array indices.
    pub fn key_from_str(&mut self, id: StrId) -> PropKey {
        match self[id].index {
            IndexCache::Yes(i) => return PropKey::Index(i),
            IndexCache::No => return PropKey::Name(NameKey::from_interned(self.intern(id))),
            IndexCache::Unknown => {}
        }
        self.flatten(id);
        let ix = string::parse_index(self[id].view());
        self.strings.items[id.idx()].index = ix.map_or(IndexCache::No, IndexCache::Yes);
        match ix {
            Some(i) => PropKey::Index(i),
            None => PropKey::Name(NameKey::from_interned(self.intern(id))),
        }
    }
    pub fn key(&mut self, s: &str) -> PropKey {
        let id = self.intern_str(s);
        self.key_from_str(id)
    }
    pub(crate) fn index_name(&mut self, i: u32) -> NameKey {
        let id = self.intern_str(&i.to_string());
        self.strings.items[id.idx()].index = IndexCache::Yes(i);
        NameKey::from_interned(id)
    }
    /// The key as a property-key value: a string or symbol.
    pub fn key_to_value(&mut self, k: PropKey) -> Value {
        match k {
            PropKey::Name(n) => n.to_value(),
            PropKey::Index(i) => Value::string(self.new_str(&i.to_string())),
        }
    }
    pub fn key_to_string(&mut self, k: PropKey) -> String {
        match k {
            PropKey::Index(i) => i.to_string(),
            PropKey::Name(n) => match n.as_symbol() {
                None => self.str_to_rust(StrId(n.0)),
                Some(s) => {
                    let private = self[s].private;
                    let d = self[s].description.map(|d| self.str_to_rust(d)).unwrap_or_default();
                    if private { d } else { format!("Symbol({d})") }
                }
            },
        }
    }

    // ---- other primitives ----------------------------------------------

    pub fn new_symbol(&mut self, description: Option<StrId>) -> SymId {
        self.charge(16);
        SymId(self.symbols.alloc(SymbolData { description, ..SymbolData::default() }))
    }
    pub(crate) fn alloc_symbol(&mut self, data: SymbolData) -> SymId {
        SymId(self.symbols.alloc(data))
    }
    pub fn new_bigint(&mut self, b: BigInt) -> Value {
        self.charge(32 + b.byte_size());
        Value::bigint(BigId(self.bigints.alloc(b)))
    }
    #[inline]
    pub(crate) fn new_box(&mut self, v: Value) -> Value {
        self.charge(8);
        Value::boxed(BoxId(self.boxes.alloc(v)))
    }

    // ---- objects and shapes --------------------------------------------

    #[inline]
    pub(crate) fn alloc(&mut self, o: Object) -> ObjId {
        self.charge(64 + o.slots.capacity() * 8);
        ObjId(self.objects.alloc(o))
    }
    /// The empty shape for objects with the given prototype.
    pub fn root_shape(&mut self, proto: Option<ObjId>) -> ShapeId {
        if let Some(&s) = self.roots.get(&proto) {
            return s;
        }
        if let Some(p) = proto {
            self[p].flags |= flag::IS_PROTO;
        }
        let s = ShapeId(self.shapes.alloc(Shape::root(proto)));
        self.roots.insert(proto, s);
        s
    }
    pub fn new_object(&mut self, proto: Option<ObjId>, kind: Kind) -> ObjId {
        let shape = self.root_shape(proto);
        self.alloc(Object::new(shape, kind))
    }
    #[inline]
    pub fn proto_of(&self, id: ObjId) -> Option<ObjId> {
        self[self[id].shape].proto
    }

    fn note_proto_change(&mut self, id: ObjId) {
        if self[id].has(flag::IS_PROTO | flag::WATCHED) {
            self.proto_epoch = self.proto_epoch.wrapping_add(1).max(1);
        }
    }

    /// The shared shape reached by adding `key`, if shapes can still be shared.
    pub(crate) fn shape_with(&mut self, sid: ShapeId, key: NameKey, attrs: u8) -> Option<ShapeId> {
        match self[sid].plan_add(key, attrs) {
            AddResult::Shared(s) => Some(s),
            AddResult::Unique => None,
            AddResult::NeedsChild => {
                let child = self[sid].child(key, attrs);
                self.charge(64 + child.props.len() * 8);
                let new = ShapeId(self.shapes.alloc(child));
                self.shapes.items[sid.idx()].add_transition(key, attrs, new);
                Some(new)
            }
        }
    }

    /// Appends a property the object is known not to have.
    pub(crate) fn add_prop(&mut self, id: ObjId, key: NameKey, value: Value, attrs: u8) {
        let sid = self[id].shape;
        match self.shape_with(sid, key, attrs) {
            Some(s) => self[id].shape = s,
            None => {
                self.make_unique(id, false);
                let sid = self[id].shape;
                self.shapes.items[sid.idx()].push_unique(key, attrs);
            }
        }
        self.charge(8);
        self[id].slots.push(value);
        self.note_proto_change(id);
    }

    /// Gives the object a private shape. With `fresh`, an already private shape
    /// moves to a new id so that inline caches keyed on the old one miss.
    fn make_unique(&mut self, id: ObjId, fresh: bool) {
        let sid = self[id].shape;
        if self[sid].unique {
            if fresh {
                let s = std::mem::take(&mut self.shapes.items[sid.idx()]);
                // The old id stays allocated (as an empty shape) until the next
                // collection has cleared the caches that mention it.
                self[id].shape = ShapeId(self.shapes.alloc(s));
            }
            return;
        }
        let copy = self[sid].to_unique();
        self.charge(64 + copy.props.len() * 16);
        self[id].shape = ShapeId(self.shapes.alloc(copy));
    }

    pub fn set_proto(&mut self, id: ObjId, proto: Option<ObjId>) {
        self.materialize_fn(id);
        if self.proto_of(id) == proto {
            return;
        }
        let root = self.root_shape(proto);
        if self[self[id].shape].props.is_empty() {
            self[id].shape = root;
        } else {
            self.make_unique(id, true);
            let sid = self[id].shape;
            self.shapes.items[sid.idx()].proto = proto;
        }
        self.note_proto_change(id);
    }

    /// Functions get `length`, `name` and `prototype` as real properties only
    /// when somebody looks.
    pub(crate) fn materialize_fn(&mut self, id: ObjId) {
        if !self[id].has(flag::LAZY_FN) {
            return;
        }
        self[id].flags &= !flag::LAZY_FN;
        let (name, len, proto_of_new) = match &self[id].kind {
            Kind::Closure(c) => (c.func.name, c.func.length as i32, c.func.has_prototype()),
            Kind::Native(n) => (n.name, n.len as i32, false),
            Kind::NativeClosure(n) => (n.native.name, n.native.len as i32, false),
            Kind::HostFn(h) => (h.name, 0, false),
            _ => return,
        };
        self.add_prop(id, NameKey::from_interned(names::LENGTH), Value::int(len), attr::C);
        self.add_prop(id, NameKey::from_interned(names::NAME), Value::string(name), attr::C);
        if proto_of_new {
            // Generator functions get a bare prototype; others link back.
            let (parent, link) = match &self[id].kind {
                Kind::Closure(c) if c.func.is_generator && c.func.is_async => (self.protos.async_generator, false),
                Kind::Closure(c) if c.func.is_generator => (self.protos.generator, false),
                _ => (self.protos.object, true),
            };
            let p = self.new_object(parent, Kind::Ordinary);
            if link {
                self.add_prop(p, NameKey::from_interned(names::CONSTRUCTOR), Value::object(id), attr::HIDDEN);
            }
            self.add_prop(id, NameKey::from_interned(names::PROTOTYPE), Value::object(p), attr::W);
        }
    }

    /// Kinds that store integer keys as elements rather than as named slots.
    fn has_elements(kind: &Kind) -> bool {
        matches!(kind, Kind::Ordinary | Kind::Indexed(_) | Kind::Array(_) | Kind::SparseArray(_) | Kind::Arguments(_))
    }

    /// Combines an element's own attributes with what the object imposes on all.
    fn elem_attrs(&self, id: ObjId, own: u8) -> u8 {
        let f = self[id].flags;
        if f & flag::FROZEN != 0 && own & attr::ACCESSOR == 0 {
            own & !(attr::C | attr::W)
        } else if f & flag::SEALED != 0 {
            own & !attr::C
        } else {
            own
        }
    }

    /// Records the attributes of an element where they are not the default.
    fn set_elem_attrs(&mut self, id: ObjId, i: u32, attrs: u8) {
        let default = attrs == attr::ALL;
        let map = match &mut self[id].kind {
            Kind::Indexed(e) => &mut e.attrs,
            Kind::SparseArray(s) => &mut s.attrs,
            _ if default => return,
            _ => {
                self.make_sparse(id);
                return self.set_elem_attrs(id, i, attrs);
            }
        };
        if default {
            map.remove(&i);
        } else {
            map.insert(i, attrs);
        }
    }

    /// Makes an array's length read-only.
    pub(crate) fn fix_length(&mut self, id: ObjId) {
        self.make_sparse(id);
        if let Kind::SparseArray(s) = &mut self[id].kind {
            s.fixed = true;
        }
    }
    /// Whether an element cannot be added because the length is read-only.
    pub(crate) fn beyond_fixed_length(&self, id: ObjId, key: PropKey) -> bool {
        matches!((&self[id].kind, key), (Kind::SparseArray(s), PropKey::Index(i)) if s.fixed && i >= s.length)
    }

    /// Looks up an own property without running script. Proxies and host objects
    /// report only what is physically stored on them.
    pub fn get_own(&mut self, id: ObjId, key: PropKey) -> Option<OwnProp> {
        match key {
            PropKey::Index(i) => {
                let own = |m: &std::collections::BTreeMap<u32, u8>| {
                    if m.is_empty() { attr::ALL } else { m.get(&i).copied().unwrap_or(attr::ALL) }
                };
                let mut attrs = attr::ALL;
                let v = match &self[id].kind {
                    Kind::Array(v) | Kind::Arguments(v) => v.get(i as usize).copied().filter(|v| !v.is_hole()),
                    Kind::Indexed(e) => {
                        attrs = own(&e.attrs);
                        e.get(i)
                    }
                    Kind::Ordinary => None,
                    Kind::SparseArray(s) => {
                        attrs = own(&s.attrs);
                        s.items.get(&i).copied()
                    }
                    Kind::Primitive(p) => {
                        if let Some(u) = p.as_string().and_then(|s| self.view(s).get(i as usize)) {
                            let c = self.str_from_unit(u);
                            return Some(OwnProp { value: Value::string(c), attrs: attr::E });
                        }
                        let n = self.index_name(i);
                        return self.get_own_name(id, n);
                    }
                    Kind::TypedArray(t) => {
                        let t = *t;
                        return self.typed_get(&t, i as usize).map(|value| OwnProp { value, attrs: attr::ALL });
                    }
                    _ => {
                        let n = self.index_name(i);
                        return self.get_own_name(id, n);
                    }
                };
                let attrs = self.elem_attrs(id, attrs);
                v.map(|value| OwnProp { value, attrs })
            }
            PropKey::Name(n) => self.get_own_name(id, n),
        }
    }

    fn get_own_name(&mut self, id: ObjId, n: NameKey) -> Option<OwnProp> {
        let o = &self[id];
        if let Some((slot, attrs)) = self[o.shape].find(n) {
            return Some(OwnProp { value: o.slots[slot], attrs });
        }
        if o.has(flag::LAZY_FN) && [names::LENGTH, names::NAME, names::PROTOTYPE].contains(&StrId(n.0)) {
            self.materialize_fn(id);
            return self.get_own_name(id, n);
        }
        if n == NameKey::from_interned(names::LENGTH) {
            let frozen = o.has(flag::FROZEN) || matches!(&o.kind, Kind::SparseArray(s) if s.fixed);
            return match &o.kind {
                Kind::Array(_) | Kind::SparseArray(_) => Some(OwnProp {
                    value: Value::uint(self.array_len(id).unwrap_or(0)),
                    attrs: if frozen { 0 } else { attr::W },
                }),
                Kind::Primitive(p) => p.as_string().map(|s| OwnProp { value: Value::index(self[s].len()), attrs: 0 }),
                _ => None,
            };
        }
        if let Kind::Namespace(ns) = &o.kind {
            let name = n.as_string()?;
            let (_, b) = ns.exports.iter().find(|e| e.0 == name)?;
            return Some(OwnProp { value: self[*b], attrs: attr::W | attr::E });
        }
        None
    }

    /// Defines or overwrites an own property unconditionally.
    pub fn define(&mut self, id: ObjId, key: PropKey, value: Value, attrs: u8) {
        let n = match key {
            PropKey::Index(i) => {
                if Self::has_elements(&self[id].kind) {
                    let plain = attrs == attr::ALL && !matches!(self[id].kind, Kind::Indexed(_) | Kind::SparseArray(_));
                    if !plain && self.get_own(id, key).is_none_or(|p| p.attrs != attrs) {
                        self.set_elem_attrs(id, i, attrs);
                    }
                    self.set_element(id, i, value);
                    return;
                }
                if let Kind::TypedArray(_) = self[id].kind {
                    return;
                }
                self.index_name(i)
            }
            PropKey::Name(n) => n,
        };
        self.materialize_fn(id);
        if n == NameKey::from_interned(names::LENGTH) && matches!(self[id].kind, Kind::Array(_) | Kind::SparseArray(_))
        {
            if let Some(len) = value.as_index() {
                self.set_array_len(id, len);
            }
            return;
        }
        match self[self[id].shape].find(n) {
            Some((slot, old)) => {
                self[id].slots[slot] = value;
                if old != attrs {
                    self.make_unique(id, true);
                    let sid = self[id].shape;
                    self.shapes.items[sid.idx()].props[slot].attrs = attrs;
                    self.note_proto_change(id);
                } else if self[id].has(flag::WATCHED) {
                    self.note_proto_change(id);
                }
            }
            None => self.add_prop(id, n, value, attrs),
        }
    }

    /// Defines an ordinary (writable, enumerable, configurable) property.
    pub fn put(&mut self, id: ObjId, name: &str, value: Value) {
        let key = self.key(name);
        self.define(id, key, value, attr::ALL);
    }

    fn set_element(&mut self, id: ObjId, i: u32, value: Value) {
        let ix = i as usize;
        let mut size = 8;
        let mut sparsify = false;
        let o = &mut self.objects.items[id.idx()];
        match &mut o.kind {
            Kind::Array(v) => {
                if ix < v.len() {
                    v[ix] = value;
                } else if ix == v.len() {
                    v.push(value);
                } else if is_worth_it(v, ix) {
                    size += (ix - v.len()) * 8;
                    v.resize(ix, Value::HOLE);
                    v.push(value);
                } else {
                    sparsify = true;
                }
            }
            Kind::Arguments(v) if ix < v.len() => v[ix] = value,
            k @ Kind::Arguments(_) => {
                let Kind::Arguments(dense) = std::mem::replace(k, Kind::Ordinary) else { return };
                let mut e = Elements { dense, ..Elements::default() };
                e.set(i, value);
                *k = Kind::Indexed(Box::new(e));
            }
            Kind::SparseArray(s) => {
                s.items.insert(i, value);
                s.length = s.length.max(i + 1);
            }
            Kind::Indexed(e) => e.set(i, value),
            k @ Kind::Ordinary => {
                let mut e = Elements::default();
                e.set(i, value);
                *k = Kind::Indexed(Box::new(e));
            }
            _ => {}
        }
        self.charge(size);
        if sparsify {
            self.make_sparse(id);
            self.set_element(id, i, value);
        }
        self.note_proto_change(id);
    }

    /// Switches to a representation that can have large gaps and attributes.
    fn make_sparse(&mut self, id: ObjId) {
        let kind = &mut self[id].kind;
        match kind {
            Kind::Array(v) => {
                let length = v.len() as u32;
                let v = std::mem::take(v).into_iter().enumerate();
                let items = v.filter(|(_, v)| !v.is_hole()).map(|(i, v)| (i as u32, v)).collect();
                *kind = Kind::SparseArray(Box::new(SparseArray { length, items, ..SparseArray::default() }));
            }
            Kind::Arguments(v) => {
                let dense = std::mem::take(v);
                *kind = Kind::Indexed(Box::new(Elements { dense, ..Elements::default() }));
            }
            Kind::Ordinary => *kind = Kind::Indexed(Box::default()),
            _ => {}
        }
    }

    pub fn array_len(&self, id: ObjId) -> Option<u32> {
        match &self[id].kind {
            Kind::Array(v) => Some(v.len() as u32),
            Kind::SparseArray(s) => Some(s.length),
            _ => None,
        }
    }

    /// Smallest length an array can have: permanent elements stay.
    fn min_array_len(&self, id: ObjId) -> u32 {
        let o = &self[id];
        let last = match &o.kind {
            Kind::Array(v) if o.has(flag::SEALED) => v.iter().rposition(|v| !v.is_hole()).map(|i| i as u32),
            Kind::SparseArray(s) if o.has(flag::SEALED) => s.items.keys().next_back().copied(),
            Kind::SparseArray(s) => s.attrs.iter().rev().find(|(_, a)| **a & attr::C == 0).map(|(k, _)| *k),
            _ => None,
        };
        last.map_or(0, |i| i + 1)
    }

    /// Returns false if an element that cannot be deleted was in the way.
    pub fn set_array_len(&mut self, id: ObjId, len: u32) -> bool {
        let min = self.min_array_len(id);
        let ok = len >= min;
        let len = len.max(min);
        let mut sparsify = false;
        match &mut self[id].kind {
            Kind::Array(v) => {
                if len as usize <= v.len() || len as usize <= DENSE_GAP_LIMIT {
                    v.resize(len as usize, Value::HOLE);
                    if v.capacity() > 1024 && v.len() * 4 < v.capacity() {
                        v.shrink_to_fit();
                    }
                } else {
                    sparsify = true;
                }
            }
            Kind::SparseArray(s) => {
                s.items.split_off(&len);
                s.attrs.split_off(&len);
                s.length = len;
            }
            _ => {}
        }
        if sparsify {
            self.make_sparse(id);
            self.set_array_len(id, len);
        }
        self.charge(len as usize / 4);
        ok
    }

    /// Deletes an own property. Returns false if it is not configurable.
    pub fn delete_own(&mut self, id: ObjId, key: PropKey) -> bool {
        let n = match key {
            PropKey::Index(i) if Self::has_elements(&self[id].kind) => {
                let Some(p) = self.get_own(id, key) else { return true };
                if p.attrs & attr::C == 0 {
                    return false;
                }
                match &mut self[id].kind {
                    Kind::Array(v) | Kind::Arguments(v) => v[i as usize] = Value::HOLE,
                    Kind::Indexed(e) => e.remove(i),
                    Kind::SparseArray(s) => {
                        s.items.remove(&i);
                        s.attrs.remove(&i);
                    }
                    _ => {}
                }
                self.note_proto_change(id);
                return true;
            }
            PropKey::Index(i) => {
                let Some(p) = self.get_own(id, key) else { return true };
                if p.attrs & attr::C == 0 || matches!(self[id].kind, Kind::TypedArray(_)) {
                    return false;
                }
                self.index_name(i)
            }
            PropKey::Name(n) => n,
        };
        let Some(p) = self.get_own_name(id, n) else { return true };
        if p.attrs & attr::C == 0 {
            return false;
        }
        let Some((slot, _)) = self[self[id].shape].find(n) else { return false };
        self.make_unique(id, true);
        let sid = self[id].shape;
        self.shapes.items[sid.idx()].remove_unique(slot);
        self[id].slots[slot] = Value::UNDEFINED;
        if self[sid].wants_compaction() {
            let keep = self.shapes.items[sid.idx()].compact();
            let o = &mut self[id];
            o.slots = keep.iter().map(|&i| o.slots[i]).collect();
        }
        self.note_proto_change(id);
        true
    }

    /// Own keys in specification order: indices, strings, symbols.
    pub fn own_keys(&mut self, id: ObjId) -> Vec<PropKey> {
        self.materialize_fn(id);
        let o = &self[id];
        let mut out: Vec<PropKey> = Vec::new();
        match &o.kind {
            Kind::Array(v) | Kind::Arguments(v) => {
                out.extend((0..v.len()).filter(|&i| !v[i].is_hole()).map(|i| PropKey::Index(i as u32)))
            }
            Kind::Indexed(e) => out.extend(e.iter().map(|(i, _)| PropKey::Index(i))),
            Kind::SparseArray(s) => out.extend(s.items.keys().map(|&i| PropKey::Index(i))),
            Kind::TypedArray(t) => out.extend((0..self.typed_len(t)).map(PropKey::Index)),
            Kind::Primitive(p) => {
                if let Some(s) = p.as_string() {
                    out.extend((0..self[s].len() as u32).map(PropKey::Index));
                }
            }
            _ => {}
        }
        let had_elements = Self::has_elements(&o.kind);
        if matches!(&o.kind, Kind::Array(_) | Kind::SparseArray(_))
            || matches!(&o.kind, Kind::Primitive(p) if p.is_string())
        {
            out.push(names::LENGTH.into());
        }
        if let Kind::Namespace(ns) = &o.kind {
            out.extend(ns.exports.iter().map(|e| PropKey::from(e.0)));
        }
        let shape = &self[o.shape];
        out.reserve(shape.props.len());
        let mut has_symbols = false;
        for (_, p) in shape.iter() {
            if p.key.is_symbol() {
                has_symbols = true;
                continue;
            }
            match self[StrId(p.key.0)].index {
                IndexCache::Yes(i) if !had_elements => out.push(PropKey::Index(i)),
                _ => out.push(PropKey::Name(p.key)),
            }
        }
        if !had_elements && out.iter().any(|k| matches!(k, PropKey::Index(_))) {
            // Stable: indices first in numeric order, names keep their order.
            out.sort_by_key(|k| match k {
                PropKey::Index(i) => (0, *i),
                PropKey::Name(_) => (1, 0),
            });
        }
        if has_symbols {
            for (_, p) in shape.iter() {
                if let Some(s) = p.key.as_symbol() {
                    if !self[s].private {
                        out.push(PropKey::Name(p.key));
                    }
                }
            }
        }
        out
    }

    /// Number of own named properties, cheaply.
    pub(crate) fn named_count(&self, id: ObjId) -> usize {
        self[self[id].shape].len_live()
    }

    /// Applies `Object.freeze` / `Object.seal` / `Object.preventExtensions`.
    pub(crate) fn restrict(&mut self, id: ObjId, seal: bool, freeze: bool) {
        self.materialize_fn(id);
        self[id].flags &= !flag::EXTENSIBLE;
        if !seal && !freeze {
            return;
        }
        self[id].flags |= if freeze { flag::FROZEN | flag::SEALED } else { flag::SEALED };
        let changed = |p: &Prop| {
            let mut a = p.attrs & !attr::C;
            if freeze && a & attr::ACCESSOR == 0 {
                a &= !attr::W;
            }
            a
        };
        if self[self[id].shape].iter().any(|(_, p)| changed(&p) != p.attrs) {
            self.make_unique(id, true);
            let sid = self[id].shape;
            for p in self.shapes.items[sid.idx()].props.iter_mut().filter(|p| p.is_live()) {
                p.attrs = changed(p);
            }
            self.note_proto_change(id);
        }
    }

    /// The empty shape for objects whose property accesses are intercepted. It is
    /// never shared with ordinary objects, so inline caches cannot confuse them.
    pub(crate) fn exotic_shape(&mut self, proto: Option<ObjId>) -> ShapeId {
        if let Some(&s) = self.exotic_roots.get(&proto) {
            return s;
        }
        if let Some(p) = proto {
            self[p].flags |= flag::IS_PROTO;
        }
        let s = ShapeId(self.shapes.alloc(Shape::root(proto)));
        self.exotic_roots.insert(proto, s);
        s
    }
    /// Moves an object with a private shape to a new shape id, so that every
    /// inline cache that knows the object misses.
    pub(crate) fn invalidate_caches(&mut self, id: ObjId) {
        self.make_unique(id, true);
    }

    // ---- integer-indexed views -----------------------------------------

    /// Number of elements; none once the buffer is detached.
    #[inline]
    pub(crate) fn typed_len(&self, t: &TypedArray) -> u32 {
        if self[t.buffer].has(flag::DETACHED) { 0 } else { t.length }
    }

    /// Reads an element of a typed array; `None` when out of range.
    #[inline]
    pub(crate) fn typed_get(&mut self, t: &TypedArray, i: usize) -> Option<Value> {
        if i >= t.length as usize {
            return None;
        }
        let Kind::ArrayBuffer(b) = &self[t.buffer].kind else { return None };
        self.decode(t.ty, b, t.offset as usize + i * t.ty.size(), true)
            .or_else(|| self.decode_bigint(t, t.offset as usize + i * 8))
    }
    /// Decodes a number; BigInt types yield `None`.
    #[inline(always)]
    pub(crate) fn decode(&self, ty: ElemType, b: &[u8], at: usize, little: bool) -> Option<Value> {
        macro_rules! num {
            ($t:ty) => {{
                let raw = b.get(at..at + size_of::<$t>())?.try_into().ok()?;
                if little { <$t>::from_le_bytes(raw) } else { <$t>::from_be_bytes(raw) }
            }};
        }
        Some(match ty {
            ElemType::F64 => Value::double(num!(f64)),
            ElemType::F32 => Value::double(num!(f32) as f64),
            ElemType::U8 | ElemType::U8Clamped => Value::int(*b.get(at)? as i32),
            ElemType::I8 => Value::int(*b.get(at)? as i8 as i32),
            ElemType::I16 => Value::int(num!(i16) as i32),
            ElemType::U16 => Value::int(num!(u16) as i32),
            ElemType::I32 => Value::int(num!(i32)),
            ElemType::U32 => Value::uint(num!(u32)),
            ElemType::F16 => Value::double(crate::numconv::f16_to_f64(num!(u16))),
            ElemType::I64 | ElemType::U64 => return None,
        })
    }
    fn decode_bigint(&mut self, t: &TypedArray, at: usize) -> Option<Value> {
        let Kind::ArrayBuffer(b) = &self[t.buffer].kind else { return None };
        let raw = u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?);
        let v = if t.ty == ElemType::I64 { BigInt::from_i64(raw as i64) } else { BigInt::from_u64(raw) };
        Some(self.new_bigint(v))
    }
    /// Encodes an already converted value (a number, or a BigInt for BigInt
    /// types) in little-endian order. Returns the number of bytes used.
    #[inline(always)]
    pub(crate) fn encode(&self, ty: ElemType, v: Value) -> ([u8; 8], usize) {
        let mut out = [0u8; 8];
        macro_rules! put {
            ($e:expr) => {{
                let raw = $e.to_le_bytes();
                out[..raw.len()].copy_from_slice(&raw);
                raw.len()
            }};
        }
        let int = |v: Value| if v.is_int() { v.as_int() } else { crate::numconv::to_int32(v.as_num()) };
        let n = match ty {
            ElemType::F64 => put!(v.as_num()),
            ElemType::F32 => put!((v.as_num() as f32)),
            ElemType::I8 | ElemType::U8 => put!((int(v) as u8)),
            ElemType::U8Clamped => put!((crate::numconv::round_even(v.as_num().clamp(0.0, 255.0)) as u8)),
            ElemType::I16 | ElemType::U16 => put!((int(v) as u16)),
            ElemType::I32 | ElemType::U32 => put!(int(v)),
            ElemType::F16 => put!(crate::numconv::f64_to_f16(v.as_num())),
            ElemType::I64 | ElemType::U64 => {
                put!(v.as_bigint().map_or(0, |b| self[b].to_u64_wrapping()))
            }
        };
        (out, n)
    }
    /// Stores an already converted value; out-of-range writes are ignored.
    #[inline]
    pub(crate) fn typed_put(&mut self, t: &TypedArray, i: usize, v: Value) {
        if i >= t.length as usize {
            return;
        }
        let (raw, n) = self.encode(t.ty, v);
        let at = t.offset as usize + i * n;
        if let Kind::ArrayBuffer(b) = &mut self[t.buffer].kind {
            if let Some(dst) = b.get_mut(at..at + n) {
                dst.copy_from_slice(&raw[..n]);
            }
        }
    }

    /// Raw slot access for engine-managed fields at fixed positions.
    pub(crate) fn slot(&self, id: ObjId, i: usize) -> Value {
        self[id].slots[i]
    }

    // ---- garbage collection --------------------------------------------

    pub(crate) fn begin_gc(&mut self) -> Marker<'_> {
        self.gc_epoch = self.gc_epoch.wrapping_add(1);
        let mut m = Marker {
            objects: &self.objects.items,
            obj_state: &mut self.objects.state,
            strings: &self.strings.items,
            str_state: &mut self.strings.state,
            symbols: &self.symbols.items,
            sym_state: &mut self.symbols.state,
            big_state: &mut self.bigints.state,
            boxes: &self.boxes.items,
            box_state: &mut self.boxes.state,
            shapes: &self.shapes.items,
            shape_state: &mut self.shapes.state,
            gray: Vec::new(),
            epoch: self.gc_epoch,
            funcs: Vec::new(),
            weak: Vec::new(),
            host_refs: Vec::new(),
        };
        for i in 0..names::STRINGS.len() as u32 {
            m.mark_str(StrId(i));
        }
        for i in 0..names::SYMBOLS.len() as u32 {
            m.mark(Value::symbol(SymId(i)));
        }
        for &c in &self.chars {
            m.mark_str(c);
        }
        m
    }

    /// Empties weak references to objects that are about to be freed. Returns the
    /// `(callback, held value)` pairs of finalization registries to notify.
    pub(crate) fn clear_weak(&mut self, containers: Vec<ObjId>) -> Vec<(Value, Value)> {
        let mut notify = Vec::new();
        let (obj_state, sym_state) = (&self.objects.state, &self.symbols.state);
        let alive = |v: Value| match (v.as_object(), v.as_symbol()) {
            (Some(o), _) => obj_state[o.idx()] == BLACK,
            (_, Some(s)) => sym_state[s.idx()] == BLACK,
            _ => true,
        };
        for id in containers {
            match &mut self.objects.items[id.idx()].kind {
                Kind::WeakMap(m) | Kind::WeakSet(m) => m.retain_keys(alive),
                Kind::WeakRef(v) => {
                    if !alive(*v) {
                        *v = Value::UNDEFINED;
                    }
                }
                Kind::FinalizationRegistry(r) => {
                    let callback = r.0;
                    r.1.retain(|e| {
                        let keep = alive(e.target);
                        if !keep {
                            notify.push((callback, e.held));
                        }
                        keep
                    });
                }
                _ => {}
            }
        }
        notify
    }

    /// Frees everything the marker did not reach. `funcs` are the live function
    /// templates, whose caches must forget dead shapes.
    pub(crate) fn finish_gc(&mut self, funcs: Vec<Rc<FuncProto>>) {
        let shape_alive = |s: u32| self.shapes.state.get(s as usize) == Some(&BLACK);
        let obj_alive = |o: u32| self.objects.state.get(o as usize) == Some(&BLACK);
        for f in &funcs {
            f.drop_dead_caches(&shape_alive, &obj_alive);
        }
        let state = &self.shapes.state;
        for (i, s) in self.shapes.items.iter_mut().enumerate() {
            if state[i] == BLACK {
                s.retain_transitions(|t| state[t.idx()] == BLACK);
            }
        }
        self.roots.retain(|_, s| state[s.idx()] == BLACK);
        self.exotic_roots.retain(|_, s| state[s.idx()] == BLACK);
        let dead_interned =
            self.interned.iter().filter(|&&n| n != 0 && self.strings.state[n as usize - 1] != BLACK).count();
        if dead_interned > 0 {
            let live = self.interned_count - dead_interned;
            let cap = (live * 4).next_power_of_two().max(4096);
            let state = std::mem::take(&mut self.strings.state);
            self.rebuild_interned(cap, |id| state[id.idx()] == BLACK);
            self.strings.state = state;
        }
        self.objects.sweep();
        self.strings.sweep();
        self.symbols.sweep();
        self.bigints.sweep();
        self.boxes.sweep();
        self.shapes.sweep();
        self.allocated = 0;
        self.live = self.live_bytes();
        self.threshold = MIN_THRESHOLD.max(self.live);
    }

    pub(crate) fn live_bytes(&self) -> usize {
        self.objects.items.iter().map(|o| 64 + o.byte_size()).sum::<usize>()
            + self.strings.items.iter().map(|s| 48 + s.byte_size()).sum::<usize>()
            + self.boxes.items.len() * 8
    }

    /// Releases a shape id immediately; only for shapes no cache can mention.
    #[allow(dead_code)]
    pub(crate) fn release_shape(&mut self, s: ShapeId) {
        self.shapes.release(s.0);
    }
}

/// The marking phase of a collection.
pub struct Marker<'a> {
    objects: &'a [Object],
    obj_state: &'a mut [u8],
    strings: &'a [JsStr],
    str_state: &'a mut [u8],
    symbols: &'a [SymbolData],
    sym_state: &'a mut [u8],
    big_state: &'a mut [u8],
    boxes: &'a [Value],
    box_state: &'a mut [u8],
    shapes: &'a [Shape],
    shape_state: &'a mut [u8],
    gray: Vec<Value>,
    epoch: u32,
    pub(crate) funcs: Vec<Rc<FuncProto>>,
    pub(crate) weak: Vec<ObjId>,
    /// Embedder objects reached so far and not yet reported to the host.
    pub(crate) host_refs: Vec<HostRef>,
}

impl Marker<'_> {
    #[inline]
    pub fn mark(&mut self, v: Value) {
        if v.is_number() {
            return;
        }
        if let Some(o) = v.as_object() {
            let s = &mut self.obj_state[o.idx()];
            if *s == WHITE {
                *s = BLACK;
                self.gray.push(v);
            }
        } else if let Some(s) = v.as_string() {
            self.mark_str(s);
        } else if let Some(b) = v.as_box() {
            let s = &mut self.box_state[b.idx()];
            if *s == WHITE {
                *s = BLACK;
                self.mark(self.boxes[b.idx()]);
            }
        } else if let Some(y) = v.as_symbol() {
            let s = &mut self.sym_state[y.idx()];
            if *s == WHITE {
                *s = BLACK;
                if let Some(d) = self.symbols[y.idx()].description {
                    self.mark_str(d);
                }
            }
        } else if let Some(b) = v.as_bigint() {
            let s = &mut self.big_state[b.idx()];
            if *s == WHITE {
                *s = BLACK;
            }
        }
    }
    pub fn mark_all(&mut self, vs: &[Value]) {
        for &v in vs {
            self.mark(v);
        }
    }
    pub fn mark_str(&mut self, id: StrId) {
        let s = &mut self.str_state[id.idx()];
        if *s != WHITE {
            return;
        }
        *s = BLACK;
        let str = &self.strings[id.idx()];
        if let StrData::Rope { .. } = str.data {
            self.gray.push(Value::string(id));
        }
        if let Some(a) = str.atom() {
            if a != id {
                self.mark_str(a);
            }
        }
    }
    pub fn mark_key(&mut self, k: NameKey) {
        self.mark(k.to_value());
    }
    pub fn mark_prop_key(&mut self, k: PropKey) {
        if let PropKey::Name(n) = k {
            self.mark_key(n);
        }
    }
    pub fn mark_shape(&mut self, id: ShapeId) {
        let s = &mut self.shape_state[id.idx()];
        if *s != WHITE {
            return;
        }
        *s = BLACK;
        let shape = &self.shapes[id.idx()];
        if let Some(p) = shape.proto {
            self.mark(Value::object(p));
        }
        for (_, p) in shape.iter() {
            self.mark_key(p.key);
        }
    }
    pub(crate) fn mark_closure(&mut self, c: &Closure) {
        self.mark_func(&c.func);
        self.mark_all(&c.upvals);
        self.mark(c.this_val);
        self.mark(c.home.get());
        self.mark(c.fields.get());
    }
    pub(crate) fn mark_func(&mut self, f: &Rc<FuncProto>) {
        if f.gc_epoch.replace(self.epoch) == self.epoch {
            return;
        }
        f.trace(self);
        self.funcs.push(f.clone());
    }
    pub fn is_marked(&self, v: Value) -> bool {
        if let Some(o) = v.as_object() {
            self.obj_state[o.idx()] == BLACK
        } else if let Some(s) = v.as_symbol() {
            self.sym_state[s.idx()] == BLACK
        } else {
            true
        }
    }

    /// Traces until no gray objects are left.
    pub(crate) fn drain(&mut self) {
        while let Some(v) = self.gray.pop() {
            if let Some(s) = v.as_string() {
                // Rope spine: follow the left edge iteratively.
                let mut cur = s;
                while let StrData::Rope { left, right, .. } = self.strings[cur.idx()].data {
                    self.mark_str(right);
                    if self.str_state[left.idx()] != WHITE {
                        break;
                    }
                    self.str_state[left.idx()] = BLACK;
                    if let Some(a) = self.strings[left.idx()].atom() {
                        self.mark_str(a);
                    }
                    cur = left;
                }
            } else if let Some(o) = v.as_object() {
                self.trace_object(o);
            }
        }
    }

    fn trace_object(&mut self, id: ObjId) {
        let objects = self.objects;
        let o = &objects[id.idx()];
        self.mark_shape(o.shape);
        self.mark_all(&o.slots);
        match &o.kind {
            Kind::Free | Kind::Ordinary | Kind::Error | Kind::Date(_) | Kind::Intl(_) | Kind::ArrayBuffer(_) => {}
            Kind::Native(n) => self.mark_str(n.name),
            Kind::NativeClosure(n) => {
                self.mark_str(n.native.name);
                self.mark_all(&n.captures);
            }
            Kind::HostFn(h) => self.mark_str(h.name),
            Kind::Array(v) | Kind::Arguments(v) => self.mark_all(v),
            Kind::Indexed(e) => {
                self.mark_all(&e.dense);
                for v in e.sparse.values() {
                    self.mark(*v);
                }
            }
            Kind::SparseArray(s) => {
                for v in s.items.values() {
                    self.mark(*v);
                }
            }
            Kind::Closure(c) => self.mark_closure(c),
            Kind::Bound(b) => {
                self.mark(b.target);
                self.mark(b.this_val);
                self.mark_all(&b.args);
            }
            Kind::Primitive(v) => self.mark(*v),
            Kind::RegExp(r) => self.mark_str(r.source),
            Kind::Map(m) => {
                for (k, v) in m.iter() {
                    self.mark(k);
                    self.mark(v);
                }
            }
            Kind::Set(m) => {
                for (k, _) in m.iter() {
                    self.mark(k);
                }
            }
            Kind::WeakMap(_) | Kind::WeakSet(_) | Kind::WeakRef(_) => self.weak.push(id),
            Kind::FinalizationRegistry(r) => {
                self.mark(r.0);
                for e in &r.1 {
                    self.mark(e.held);
                }
                self.weak.push(id);
            }
            Kind::TypedArray(t) | Kind::DataView(t) => self.mark(Value::object(t.buffer)),
            Kind::Promise(p) => p.trace(self),
            Kind::Proxy(p) => {
                self.mark(p.target);
                self.mark(p.handler);
            }
            Kind::Coroutine(c) => c.trace(self),
            Kind::Iter(it) => match &**it {
                IterState::Array { target, .. } => self.mark(*target),
                IterState::Map { target, .. } | IterState::Set { target, .. } => self.mark(Value::object(*target)),
                IterState::String { string, .. } => self.mark_str(*string),
                IterState::RegExpMatches { regexp, string, .. } => {
                    self.mark(*regexp);
                    self.mark_str(*string);
                }
                IterState::Helper(h) => {
                    self.mark_all(&[h.iter, h.next, h.func]);
                    if let Some((a, b)) = h.inner {
                        self.mark(a);
                        self.mark(b);
                    }
                }
                IterState::Wrap { iter, next } => {
                    self.mark(*iter);
                    self.mark(*next);
                }
                IterState::Exhausted => {}
            },
            Kind::Namespace(ns) => {
                for (n, b) in &ns.exports {
                    self.mark_str(*n);
                    self.mark(Value::boxed(*b));
                }
            }
            Kind::Accessor { get, set } => {
                self.mark(*get);
                self.mark(*set);
            }
            Kind::Host(h) => self.host_refs.push(*h),
        }
    }

    /// Lists the weak containers that survived, for clearing once marking is done.
    pub(crate) fn take_weak(&mut self) -> Vec<ObjId> {
        std::mem::take(&mut self.weak)
    }

    /// Marks values of weak-map entries whose keys are alive. Returns whether
    /// anything new was reached.
    pub(crate) fn trace_ephemerons(&mut self) -> bool {
        let mut progress = false;
        for i in 0..self.weak.len() {
            let objects = self.objects;
            if let Kind::WeakMap(m) = &objects[self.weak[i].idx()].kind {
                for (k, v) in m.iter() {
                    if self.is_marked(k) {
                        let before = self.gray.len();
                        self.mark(v);
                        progress |= self.gray.len() > before;
                    }
                }
            }
        }
        progress
    }
}
