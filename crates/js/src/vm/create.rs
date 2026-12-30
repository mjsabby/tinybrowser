//! Creating objects, classes and functions from literals.

use super::*;
use crate::bytecode::{Literal, RegexLit, TemplateData};
use crate::names::{self, sym};

impl Vm {
    pub(super) fn object_literal(&mut self, lit: &Literal, slots: Vec<Value>) -> Value {
        if lit.shape.get() == PropCache::EMPTY {
            let mut shape = Some(self.object_shape);
            for &k in &lit.keys {
                shape = shape.and_then(|s| self.heap.shape_with(s, k, attr::ALL));
            }
            match shape {
                Some(s) => lit.shape.set(s.0),
                None => {
                    // Too many different objects start like this one.
                    let o = self.new_object();
                    for (&k, v) in lit.keys.iter().zip(slots) {
                        self.heap.define(o, PropKey::Name(k), v, attr::ALL);
                    }
                    return Value::object(o);
                }
            }
        }
        let mut o = Object::new(ShapeId(lit.shape.get()), Kind::Ordinary);
        o.slots = slots;
        Value::object(self.heap.alloc(o))
    }

    /// Appends to an array under construction.
    #[inline]
    pub(super) fn literal_push(&mut self, arr: Value, items: &[Value]) {
        if let Some(Kind::Array(a)) = arr.as_object().map(|o| &mut self.heap[o].kind) {
            a.extend_from_slice(items);
            self.heap.charge(items.len() * 8);
        }
    }

    /// Elements of an array the engine built itself.
    pub(super) fn array_items(&self, arr: Value) -> Vec<Value> {
        match arr.as_object().map(|o| &self.heap[o].kind) {
            Some(Kind::Array(a)) => a.iter().map(|v| v.or_undefined()).collect(),
            _ => Vec::new(),
        }
    }

    pub(super) fn make_arguments(&mut self, list: Vec<Value>) -> Value {
        let n = list.len();
        let p = self.realm.object_proto;
        let o = self.heap.new_object(Some(p), Kind::Arguments(list));
        self.heap.define(o, names::LENGTH.into(), Value::index(n), attr::HIDDEN);
        let values = Value::object(self.realm.array_values);
        self.heap.define(o, sym::ITERATOR.into(), values, attr::HIDDEN);
        Value::object(o)
    }

    pub(super) fn regex_literal(&mut self, r: &RegexLit) -> JsResult<Value> {
        if r.compiled.get().is_none() {
            let compiled = self.compile_regexp(r.source, r.flags)?;
            let _ = r.compiled.set(compiled);
        }
        match r.compiled.get() {
            Some((flags, program)) => {
                let p = self.realm.regexp_proto;
                Ok(self.new_regexp(p, r.source, *flags, program.clone()))
            }
            None => Ok(Value::UNDEFINED),
        }
    }

    /// The strings array of a tagged template, created once per site.
    pub(super) fn template_object(&mut self, t: &TemplateData) -> Value {
        if t.object.get().is_undefined() {
            let cooked = t.parts.iter().map(|p| p.0).collect();
            let raw = t.parts.iter().map(|p| Value::string(p.1)).collect();
            let raw = self.new_array(raw);
            let strings = self.new_array(cooked);
            if let (Some(s), Some(r)) = (strings.as_object(), raw.as_object()) {
                self.heap.restrict(r, true, true);
                self.heap.define(s, names::RAW.into(), raw, 0);
                self.heap.restrict(s, true, true);
            }
            t.object.set(strings);
        }
        t.object.get()
    }

    /// Creates a class: constructor and prototype object.
    pub(super) fn make_class(
        &mut self,
        func: Rc<FuncProto>,
        upvals: Vec<Value>,
        parent: Option<Value>,
    ) -> JsResult<(Value, Value)> {
        let (ctor_proto, proto_parent) = match parent {
            None => (self.realm.function_proto, Some(self.realm.object_proto)),
            Some(p) if p.is_null() => (self.realm.function_proto, None),
            Some(p) => {
                let Some(o) = p.as_object().filter(|_| self.is_constructor(p)) else {
                    let n = self.operand_name(p);
                    return self.type_error(format!("Class extends value {n} is not a constructor or null"));
                };
                let pp = self.get(p, names::PROTOTYPE.into())?;
                if !pp.is_object() && !pp.is_null() {
                    return self.type_error("Class extends value does not have valid prototype property undefined");
                }
                (o, pp.as_object())
            }
        };
        let (name, len) = (func.name, func.length);
        let ctor = self.make_closure(func, upvals, Value::UNDEFINED);
        self.heap[ctor].flags &= !flag::LAZY_FN;
        if ctor_proto != self.realm.function_proto {
            self.heap.set_proto(ctor, Some(ctor_proto));
        }
        let proto = self.heap.new_object(proto_parent, Kind::Ordinary);
        self.heap.define(ctor, names::LENGTH.into(), Value::int(len as i32), attr::C);
        self.heap.define(ctor, names::NAME.into(), Value::string(name), attr::C);
        self.heap.define(ctor, names::PROTOTYPE.into(), Value::object(proto), 0);
        self.heap.define(proto, names::CONSTRUCTOR.into(), Value::object(ctor), attr::HIDDEN);
        Ok((Value::object(ctor), Value::object(proto)))
    }

    fn is_private_key(&self, key: PropKey) -> bool {
        matches!(key, PropKey::Name(n) if n.as_symbol().is_some_and(|s| self.heap[s].private))
    }

    pub(super) fn define_method(&mut self, target: Value, key: Value, f: Value) -> JsResult<()> {
        let key = self.to_key(key)?;
        let attrs = if self.is_private_key(key) { 0 } else { attr::HIDDEN };
        if let Some(o) = target.as_object() {
            if self.heap.get_own(o, key).is_some_and(|p| p.attrs & attr::C == 0) {
                let k = self.heap.key_to_string(key);
                return self.type_error(format!("Cannot redefine property: {k}"));
            }
            self.heap.define(o, key, f, attrs);
        }
        Ok(())
    }

    /// Defines one half of an accessor, keeping the other.
    pub(super) fn define_half(&mut self, target: Value, key: Value, f: Value, getter: bool, attrs: u8) -> JsResult<()> {
        let key = self.to_key(key)?;
        let Some(o) = target.as_object() else { return Ok(()) };
        let old = self.heap.get_own(o, key).filter(|p| p.attrs & attr::ACCESSOR != 0);
        let (mut get, mut set) = match old {
            Some(p) => self.accessor_parts(p.value),
            None => (Value::UNDEFINED, Value::UNDEFINED),
        };
        *(if getter { &mut get } else { &mut set }) = f;
        self.define_accessor(o, key, Some(get), Some(set), attrs)?;
        Ok(())
    }

    /// Names a function after a key computed at run time.
    pub(super) fn name_function(&mut self, f: Value, key: Value, prefix: u16) -> JsResult<()> {
        let Some(o) = f.as_object() else { return Ok(()) };
        // A class may define a static `name` of its own.
        let own = self.heap.get_own(o, names::NAME.into());
        if !own.is_some_and(|p| p.value.is_string() && p.attrs == attr::C) {
            return Ok(());
        }
        let key = self.to_key(key)?;
        let text = match key {
            PropKey::Name(n) if n.is_symbol() && !self.is_private_key(key) => {
                let d = n.as_symbol().and_then(|s| self.heap[s].description);
                d.map(|d| format!("[{}]", self.heap.str_to_rust(d))).unwrap_or_default()
            }
            _ => self.heap.key_to_string(key),
        };
        let prefix = ["", "get ", "set "][prefix as usize];
        let s = self.str(&format!("{prefix}{text}"));
        self.heap.define(o, names::NAME.into(), s, attr::C);
        Ok(())
    }

    /// Copies own enumerable properties, as object spread does.
    pub(crate) fn copy_props(&mut self, target: Value, source: Value, except: &[PropKey]) -> JsResult<()> {
        let Some(t) = target.as_object() else { return Ok(()) };
        if source.is_nullish() {
            return Ok(());
        }
        let s = self.to_object(source)?;
        let shape = self.heap[s].shape;
        let plain = except.is_empty()
            && matches!(self.heap[s].kind, Kind::Ordinary)
            && matches!(self.heap[t].kind, Kind::Ordinary)
            && self.heap[t].shape == self.object_shape
            && self.heap[shape].proto == Some(self.realm.object_proto)
            && !self.heap[shape].unique
            && self.heap[shape].props.iter().all(|p| p.attrs == attr::ALL);
        if plain {
            // Same layout: the copy can share the shape.
            let slots = self.heap[s].slots.clone();
            self.heap.charge(slots.len() * 8);
            self.heap[t].shape = shape;
            self.heap[t].slots = slots;
            return Ok(());
        }
        for k in self.own_keys(s)? {
            if except.contains(&k) {
                continue;
            }
            let Some(p) = self.get_own(s, k)? else { continue };
            if p.attrs & attr::E != 0 {
                let v = if p.attrs & attr::ACCESSOR != 0 || matches!(self.heap[s].kind, Kind::Proxy(_)) {
                    self.get(Value::object(s), k)?
                } else {
                    p.value
                };
                self.heap.define(t, k, v, attr::ALL);
            }
        }
        Ok(())
    }

    /// `{a, b, ...rest}`: the source sits at stack index `from`, the names
    /// already taken in the `count` slots after it.
    pub(super) fn object_rest(&mut self, from: usize, count: usize) -> JsResult<Value> {
        let mut except = Vec::with_capacity(count);
        for i in 0..count {
            let k = self.stack_at(from + 1 + i);
            except.push(self.to_key(k)?);
        }
        let target = Value::object(self.new_object());
        // Script may run while copying; the result has to stay reachable.
        self.protect(target);
        let source = self.stack_at(from);
        self.copy_props(target, source, &except)?;
        self.sp -= 1;
        Ok(target)
    }
}
