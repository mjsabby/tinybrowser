//! Inline-cached access to properties and global variables.

use super::*;
use crate::names;

/// `PropCache::shape` value for a global lexical binding; the box is in `slot`.
const LEXICAL: u32 = u32::MAX - 1;
/// The same for one that may be assigned to.
const VARIABLE: u32 = u32::MAX - 2;
const NONE: u32 = PropCache::EMPTY;

impl PropCache {
    fn fill(&self, shape: ShapeId, slot: usize, holder: u32, epoch: u32, next: u32) {
        self.shape.set(shape.0);
        self.slot.set(slot as u32);
        self.holder.set(holder);
        self.epoch.set(epoch);
        self.next_shape.set(next);
    }
}

impl Vm {
    /// Whether the named properties of an object are not (only) described by its shape.
    fn is_exotic(&self, k: &Kind) -> bool {
        match k {
            Kind::Proxy(_) | Kind::Namespace(_) => true,
            Kind::Host(h) => {
                let c = &self.host_classes[h.class as usize];
                c.get.is_some() || c.set.is_some()
            }
            _ => false,
        }
    }

    /// Cache hit for a read, or `None`.
    #[inline(always)]
    pub(super) fn cached_get(&self, v: Value, c: &PropCache) -> Option<Value> {
        let o = &self.heap[v.as_object()?];
        if o.shape.0 != c.shape.get() {
            return None;
        }
        let holder = c.holder.get();
        let slots = if holder == NONE {
            &o.slots
        } else if c.epoch.get() == self.heap.proto_epoch {
            &self.heap[ObjId(holder)].slots
        } else {
            return None;
        };
        slots.get(c.slot.get() as usize).copied()
    }

    /// Reads a named property and remembers where it was found.
    pub(super) fn get_named(&mut self, v: Value, c: &PropCache) -> JsResult<Value> {
        let key = PropKey::Name(c.key);
        let start = match v.as_object() {
            Some(o) => o,
            None => {
                if key == names::LENGTH.into() && v.is_string() {
                    return self.get(v, key);
                }
                let Some(p) = self.primitive_proto(v) else {
                    return self.nullish_access(v, key, "read", "reading");
                };
                if let Some(r) = self.cached_get(Value::object(p), c) {
                    return Ok(r);
                }
                p
            }
        };
        let mut cur = start;
        loop {
            let o = &self.heap[cur];
            if self.is_exotic(&o.kind) {
                return self.get_obj(start, key, v);
            }
            if let Some((slot, attrs)) = self.heap[o.shape].find(c.key) {
                let value = o.slots[slot];
                if attrs & attr::ACCESSOR != 0 {
                    return self.read_prop(OwnProp { value, attrs }, v);
                }
                let shape = self.heap[start].shape;
                if cur == start {
                    c.fill(shape, slot, NONE, 0, NONE);
                } else if !self.heap[shape].unique {
                    c.fill(shape, slot, cur.0, self.heap.proto_epoch, NONE);
                }
                return Ok(value);
            }
            // Properties that exist without a slot, such as a function's name.
            if o.has(flag::LAZY_FN) || matches!(o.kind, Kind::Array(_) | Kind::SparseArray(_) | Kind::Primitive(_)) {
                if let Some(p) = self.heap.get_own(cur, key) {
                    return self.read_prop(p, v);
                }
            }
            match self.heap.proto_of(cur) {
                Some(p) => cur = p,
                None => return Ok(Value::UNDEFINED),
            }
        }
    }

    /// Cached store; returns false on a miss.
    #[inline(always)]
    pub(super) fn cached_set(&mut self, target: Value, c: &PropCache, v: Value) -> bool {
        let Some(id) = target.as_object() else { return false };
        let epoch = self.heap.proto_epoch;
        let o = &mut self.heap[id];
        if o.shape.0 != c.shape.get() || c.holder.get() != NONE {
            return false;
        }
        let next = c.next_shape.get();
        if next == NONE {
            return match o.slots.get_mut(c.slot.get() as usize) {
                Some(s) => {
                    *s = v;
                    true
                }
                None => false,
            };
        }
        const RELEVANT: u8 = flag::EXTENSIBLE | flag::LAZY_FN | flag::IS_PROTO;
        if c.epoch.get() != epoch || o.flags & RELEVANT != flag::EXTENSIBLE {
            return false;
        }
        o.slots.push(v);
        o.shape = ShapeId(next);
        self.heap.charge(8);
        true
    }

    /// Whether `key` is found on the object or anything it inherits from.
    fn in_chain(&mut self, id: ObjId, key: PropKey) -> bool {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if self.is_exotic(&self.heap[c].kind) || self.heap.get_own(c, key).is_some() {
                return true;
            }
            cur = self.heap.proto_of(c);
        }
        false
    }

    /// Adds a property known to be absent and caches the shape transition.
    fn add_cached(&mut self, id: ObjId, c: &PropCache, v: Value, attrs: u8) {
        self.heap.materialize_fn(id);
        let old = self.heap[id].shape;
        let slot = self.heap[id].slots.len();
        self.heap.define(id, PropKey::Name(c.key), v, attrs);
        let new = self.heap[id].shape;
        if new != old && !self.heap[new].unique && !self.heap[id].has(flag::IS_PROTO) {
            c.fill(old, slot, NONE, self.heap.proto_epoch, new.0);
        }
    }

    pub(super) fn set_named(&mut self, target: Value, c: &PropCache, v: Value) -> JsResult<()> {
        let key = PropKey::Name(c.key);
        let Some(id) = target.as_object() else { return self.set(target, key, v) };
        let o = &self.heap[id];
        if !self.is_exotic(&o.kind) {
            let shape = o.shape;
            if let Some((slot, attrs)) = self.heap[shape].find(c.key) {
                if attrs & (attr::W | attr::ACCESSOR) == attr::W && !o.has(flag::WATCHED) {
                    self.heap[id].slots[slot] = v;
                    c.fill(shape, slot, NONE, 0, NONE);
                    return Ok(());
                }
            } else if o.has(flag::EXTENSIBLE) && !self.in_chain(id, key) {
                self.add_cached(id, c, v, attr::ALL);
                return Ok(());
            }
        }
        self.set(target, key, v)
    }

    /// Defines a class field or a literal's property on `target`.
    pub(super) fn define_field(&mut self, target: Value, c: &PropCache, v: Value) -> JsResult<()> {
        let Some(id) = target.as_object() else { return Ok(()) };
        let key = PropKey::Name(c.key);
        let private = c.key.as_symbol().is_some_and(|s| self.heap[s].private);
        let exists = self.heap.get_own(id, key).is_some();
        if private {
            if exists {
                let k = self.heap.key_to_string(key);
                return self.type_error(format!("Cannot initialize {k} twice on the same object"));
            }
            self.add_cached(id, c, v, attr::W);
            return Ok(());
        }
        if exists || !self.heap[id].has(flag::EXTENSIBLE) || self.is_exotic(&self.heap[id].kind) {
            return self.create_data(id, key, v);
        }
        self.add_cached(id, c, v, attr::ALL);
        Ok(())
    }

    pub(super) fn get_private_cached(&mut self, v: Value, c: &PropCache) -> JsResult<Value> {
        if let Some(id) = v.as_object() {
            let shape = self.heap[id].shape;
            if let Some((slot, attrs)) = self.heap[shape].find(c.key) {
                if attrs & attr::ACCESSOR == 0 {
                    c.fill(shape, slot, NONE, 0, NONE);
                    return Ok(self.heap[id].slots[slot]);
                }
            }
        }
        self.get_private(v, c.key)
    }
    pub(super) fn set_private_cached(&mut self, target: Value, c: &PropCache, v: Value) -> JsResult<()> {
        if let Some(id) = target.as_object() {
            let shape = self.heap[id].shape;
            if let Some((slot, attrs)) = self.heap[shape].find(c.key) {
                if attrs & (attr::ACCESSOR | attr::W) == attr::W {
                    c.fill(shape, slot, NONE, 0, NONE);
                    self.heap[id].slots[slot] = v;
                    return Ok(());
                }
            }
        }
        self.set_private(target, c.key, v)
    }

    // ---- elements ------------------------------------------------------

    /// Element reads that need no conversions or prototype lookups.
    #[inline(always)]
    pub(super) fn fast_elem(&mut self, v: Value, key: Value) -> Option<Value> {
        // Negative numbers become huge indices and miss.
        let i = if key.is_int() { key.as_int() as u32 as usize } else { key.as_index()? as usize };
        if let Some(id) = v.as_object() {
            return match &self.heap[id].kind {
                Kind::Array(a) => a.get(i).copied().filter(|v| !v.is_hole()),
                Kind::TypedArray(t) => {
                    let t = *t;
                    self.heap.typed_get(&t, i)
                }
                _ => None,
            };
        }
        let u = self.heap.view(v.as_string()?).get(i)?;
        Some(Value::string(self.heap.str_from_unit(u)))
    }

    #[inline(always)]
    pub(super) fn fast_set_elem(&mut self, target: Value, key: Value, v: Value) -> bool {
        let Some(id) = target.as_object() else { return false };
        let i = if key.is_int() {
            key.as_int() as u32 as usize
        } else {
            match key.as_index() {
                Some(i) => i as usize,
                None => return false,
            }
        };
        let o = &mut self.heap[id];
        match &mut o.kind {
            Kind::Array(a) if o.flags & (flag::FROZEN | flag::EXTENSIBLE) == flag::EXTENSIBLE => {
                if let Some(s) = a.get_mut(i) {
                    *s = v;
                    return true;
                }
                if i == a.len() {
                    a.push(v);
                    self.heap.charge(8);
                    return true;
                }
                false
            }
            Kind::TypedArray(t) if v.is_number() && !t.ty.is_bigint() => {
                let t = *t;
                self.heap.typed_put(&t, i, v);
                true
            }
            _ => false,
        }
    }

    // ---- super ---------------------------------------------------------

    pub(super) fn get_super(&mut self, home: Value, key: Value, this: Value) -> JsResult<Value> {
        let key = self.to_key(key)?;
        let Some(h) = home.as_object() else { return self.reference_error("'super' keyword unexpected here") };
        match self.proto_of(h)? {
            Some(p) => self.get_obj(p, key, this),
            None => self.nullish_access(Value::NULL, key, "read", "reading"),
        }
    }
    pub(super) fn set_super(&mut self, home: Value, key: Value, v: Value, this: Value) -> JsResult<()> {
        let key = self.to_key(key)?;
        let Some(h) = home.as_object() else { return self.reference_error("'super' keyword unexpected here") };
        let Some(start) = self.proto_of(h)? else {
            return self.nullish_access(Value::NULL, key, "set", "setting");
        };
        if !self.set_obj(start, key, v, this)? {
            let k = self.heap.key_to_string(key);
            return self.type_error(format!("Cannot assign to read only property '{k}' of object"));
        }
        Ok(())
    }

    // ---- global variables ----------------------------------------------

    #[inline(always)]
    pub(super) fn cached_global(&self, c: &PropCache) -> Option<Value> {
        let shape = c.shape.get();
        if shape == LEXICAL || shape == VARIABLE {
            let v = self.heap[BoxId(c.slot.get())];
            return if v.is_uninit() { None } else { Some(v) };
        }
        let g = &self.heap[self.realm.global];
        if g.shape.0 == shape { g.slots.get(c.slot.get() as usize).copied() } else { None }
    }

    pub(super) fn get_global(&mut self, c: &PropCache) -> JsResult<Value> {
        if let Some(l) = self.lexicals.get(&c.key) {
            let v = self.heap[l.cell];
            if v.is_uninit() {
                let n = self.heap.key_to_string(PropKey::Name(c.key));
                return self.reference_error(format!("Cannot access '{n}' before initialization"));
            }
            c.shape.set(if l.is_const { LEXICAL } else { VARIABLE });
            c.slot.set(l.cell.0);
            return Ok(v);
        }
        let g = self.realm.global;
        let shape = self.heap[g].shape;
        if let Some((slot, attrs)) = self.heap[shape].find(c.key) {
            if attrs & attr::ACCESSOR == 0 {
                c.fill(shape, slot, NONE, 0, NONE);
                return Ok(self.heap[g].slots[slot]);
            }
        }
        let key = PropKey::Name(c.key);
        if !self.has_property(g, key)? {
            let n = self.heap.key_to_string(key);
            return self.reference_error(format!("{n} is not defined"));
        }
        self.get(Value::object(g), key)
    }

    pub(super) fn set_global_var(&mut self, c: &PropCache, v: Value) -> JsResult<()> {
        if c.shape.get() == VARIABLE {
            self.heap[BoxId(c.slot.get())] = v;
            return Ok(());
        }
        let key = PropKey::Name(c.key);
        if let Some(l) = self.lexicals.get(&c.key).copied() {
            if self.heap[l.cell].is_uninit() {
                let n = self.heap.key_to_string(key);
                return self.reference_error(format!("Cannot access '{n}' before initialization"));
            }
            if l.is_const {
                return self.type_error("Assignment to constant variable.");
            }
            self.heap[l.cell] = v;
            c.shape.set(VARIABLE);
            c.slot.set(l.cell.0);
            return Ok(());
        }
        let g = self.realm.global;
        let o = &self.heap[g];
        if o.shape.0 == c.shape.get() {
            if let Some(s) = self.heap[g].slots.get_mut(c.slot.get() as usize) {
                *s = v;
                return Ok(());
            }
        }
        let shape = self.heap[g].shape;
        if let Some((slot, attrs)) = self.heap[shape].find(c.key) {
            if attrs & (attr::ACCESSOR | attr::W) == attr::W {
                c.fill(shape, slot, NONE, 0, NONE);
                self.heap[g].slots[slot] = v;
                return Ok(());
            }
        }
        if !self.has_property(g, key)? {
            let n = self.heap.key_to_string(key);
            return self.reference_error(format!("{n} is not defined"));
        }
        self.set(Value::object(g), key, v)
    }

    pub(super) fn typeof_global(&mut self, key: NameKey) -> JsResult<Value> {
        let v = match self.lexicals.get(&key) {
            Some(l) => {
                let v = self.heap[l.cell];
                if v.is_uninit() {
                    let n = self.heap.key_to_string(PropKey::Name(key));
                    return self.reference_error(format!("Cannot access '{n}' before initialization"));
                }
                v
            }
            None => self.get(Value::object(self.realm.global), PropKey::Name(key))?,
        };
        Ok(Value::string(self.type_of(v)))
    }

    pub(super) fn declare_lexical(&mut self, key: NameKey, is_const: bool) -> JsResult<()> {
        if self.lexicals.contains_key(&key) {
            let n = self.heap.key_to_string(PropKey::Name(key));
            let e = self.throw(ErrorType::Syntax, &format!("Identifier '{n}' has already been declared"));
            return Err(e);
        }
        let g = self.realm.global;
        if self.heap.get_own(g, PropKey::Name(key)).is_some() {
            // Code compiled earlier may have cached the property now shadowed.
            self.heap.invalidate_caches(g);
        }
        if let Some(cell) = self.heap.new_box(Value::UNINIT).as_box() {
            self.lexicals.insert(key, Lexical { cell, is_const });
        }
        Ok(())
    }

    /// Declares a script-level `var` or function.
    pub(super) fn declare_var(&mut self, key: NameKey, v: Option<Value>) -> JsResult<()> {
        let name = PropKey::Name(key);
        if self.lexicals.contains_key(&key) {
            let n = self.heap.key_to_string(name);
            let e = self.throw(ErrorType::Syntax, &format!("Identifier '{n}' has already been declared"));
            return Err(e);
        }
        let g = self.realm.global;
        match (v, self.heap.get_own(g, name)) {
            (None, Some(_)) => {}
            (None, None) => self.heap.define(g, name, Value::UNDEFINED, attr::W | attr::E),
            (Some(v), Some(p)) if p.attrs & attr::ACCESSOR == 0 => self.heap.define(g, name, v, p.attrs | attr::W),
            (Some(v), _) => self.heap.define(g, name, v, attr::W | attr::E),
        }
        Ok(())
    }
}
