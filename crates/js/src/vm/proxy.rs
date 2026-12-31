//! Proxy traps.

use super::*;
use crate::names;

impl Vm {
    fn proxy_parts(&mut self, p: ObjId, trap: StrId) -> JsResult<(Value, ObjId, Value)> {
        if crate::stack::is_low() {
            return self.stack_overflow();
        }
        let (target, handler) = match &self.heap[p].kind {
            Kind::Proxy(d) => (d.target, d.handler),
            _ => (Value::NULL, Value::NULL),
        };
        let Some(t) = target.as_object() else {
            let n = self.heap.str_to_rust(trap);
            return self.type_error(format!("Cannot perform '{n}' on a proxy that has been revoked"));
        };
        let f = self.get(handler, trap.into())?;
        if !f.is_nullish() && !self.is_callable(f) {
            return self.type_error("Proxy trap is not a function");
        }
        Ok((handler, t, f))
    }

    pub(crate) fn proxy_get(&mut self, p: ObjId, key: PropKey, receiver: Value) -> JsResult<Value> {
        let (h, t, f) = self.proxy_parts(p, names::GET)?;
        if f.is_nullish() {
            return self.get_obj(t, key, receiver);
        }
        let k = self.heap.key_to_value(key);
        let v = self.call(f, h, &[Value::object(t), k, receiver])?;
        if let Some(own) = self.get_own(t, key)? {
            if own.attrs & (attr::C | attr::W | attr::ACCESSOR) == 0 && !self.same_value(v, own.value) {
                return self.type_error("Proxy 'get' trap returned a different value for a constant property");
            }
        }
        Ok(v)
    }
    pub(crate) fn proxy_set(&mut self, p: ObjId, key: PropKey, val: Value, receiver: Value) -> JsResult<bool> {
        let (h, t, f) = self.proxy_parts(p, names::SET)?;
        if f.is_nullish() {
            return self.set_obj(t, key, val, receiver);
        }
        let k = self.heap.key_to_value(key);
        let r = self.call(f, h, &[Value::object(t), k, val, receiver])?;
        Ok(self.truthy(r))
    }
    pub(crate) fn proxy_has(&mut self, p: ObjId, key: PropKey) -> JsResult<bool> {
        let (h, t, f) = self.proxy_parts(p, names::HAS)?;
        if f.is_nullish() {
            return self.has_property(t, key);
        }
        let k = self.heap.key_to_value(key);
        let r = self.call(f, h, &[Value::object(t), k])?;
        Ok(self.truthy(r))
    }
    pub(crate) fn proxy_delete(&mut self, p: ObjId, key: PropKey) -> JsResult<bool> {
        let (h, t, f) = self.proxy_parts(p, names::DELETE_PROPERTY)?;
        if f.is_nullish() {
            return self.delete_obj(t, key);
        }
        let k = self.heap.key_to_value(key);
        let r = self.call(f, h, &[Value::object(t), k])?;
        Ok(self.truthy(r))
    }
    pub(crate) fn proxy_get_own(&mut self, p: ObjId, key: PropKey) -> JsResult<Option<OwnProp>> {
        let (h, t, f) = self.proxy_parts(p, names::GET_OWN_PROPERTY_DESCRIPTOR)?;
        if f.is_nullish() {
            return self.get_own(t, key);
        }
        let k = self.heap.key_to_value(key);
        let r = self.call(f, h, &[Value::object(t), k])?;
        if r.is_undefined() {
            return Ok(None);
        }
        let d = self.to_descriptor(r)?;
        let on = |b: Option<bool>, bit: u8| if b == Some(true) { bit } else { 0 };
        let attrs = on(d.enumerable, attr::E) | on(d.configurable, attr::C);
        if d.is_accessor() {
            let value = self.accessor_pair(d.get.unwrap_or_default(), d.set.unwrap_or_default());
            return Ok(Some(OwnProp { value, attrs: attrs | attr::ACCESSOR }));
        }
        Ok(Some(OwnProp { value: d.value.unwrap_or_default(), attrs: attrs | on(d.writable, attr::W) }))
    }
    pub(crate) fn proxy_define(&mut self, p: ObjId, key: PropKey, d: Descriptor) -> JsResult<bool> {
        let (h, t, f) = self.proxy_parts(p, names::DEFINE_PROPERTY)?;
        if f.is_nullish() {
            return self.define_own(t, key, d);
        }
        let k = self.heap.key_to_value(key);
        let desc = self.from_descriptor(&d);
        let r = self.call(f, h, &[Value::object(t), k, desc])?;
        Ok(self.truthy(r))
    }
    pub(crate) fn proxy_own_keys(&mut self, p: ObjId) -> JsResult<Vec<PropKey>> {
        let (h, t, f) = self.proxy_parts(p, names::OWN_KEYS)?;
        if f.is_nullish() {
            return self.own_keys(t);
        }
        let r = self.call(f, h, &[Value::object(t)])?;
        let list = self.list_from_array_like(r)?;
        let mut out = Vec::with_capacity(list.len());
        for v in list {
            if !v.is_string() && !v.is_symbol() {
                return self.type_error("Proxy 'ownKeys' trap returned a non-key value");
            }
            out.push(self.to_key(v)?);
        }
        Ok(out)
    }
    pub(crate) fn proxy_get_proto(&mut self, p: ObjId) -> JsResult<Option<ObjId>> {
        let (h, t, f) = self.proxy_parts(p, names::GET_PROTOTYPE_OF)?;
        if f.is_nullish() {
            return self.proto_of(t);
        }
        let r = self.call(f, h, &[Value::object(t)])?;
        if !r.is_object() && !r.is_null() {
            return self.type_error("Proxy 'getPrototypeOf' trap returned neither object nor null");
        }
        Ok(r.as_object())
    }
    pub(crate) fn proxy_set_proto(&mut self, p: ObjId, proto: Option<ObjId>) -> JsResult<bool> {
        let (h, t, f) = self.proxy_parts(p, names::SET_PROTOTYPE_OF)?;
        if f.is_nullish() {
            return self.set_proto_of(t, proto);
        }
        let v = proto.map_or(Value::NULL, Value::object);
        let r = self.call(f, h, &[Value::object(t), v])?;
        Ok(self.truthy(r))
    }
    pub(crate) fn proxy_is_extensible(&mut self, p: ObjId) -> JsResult<bool> {
        let (h, t, f) = self.proxy_parts(p, names::IS_EXTENSIBLE)?;
        if f.is_nullish() {
            return self.is_extensible(t);
        }
        let r = self.call(f, h, &[Value::object(t)])?;
        Ok(self.truthy(r))
    }
    pub(crate) fn proxy_prevent_extensions(&mut self, p: ObjId) -> JsResult<bool> {
        let (h, t, f) = self.proxy_parts(p, names::PREVENT_EXTENSIONS)?;
        if f.is_nullish() {
            return self.prevent_extensions(t);
        }
        let r = self.call(f, h, &[Value::object(t)])?;
        Ok(self.truthy(r))
    }
    pub(crate) fn proxy_call(&mut self, p: ObjId, this: Value, args: Vec<Value>) -> JsResult<Value> {
        let (h, t, f) = self.proxy_parts(p, names::APPLY)?;
        if f.is_nullish() {
            return self.call(Value::object(t), this, &args);
        }
        let list = self.new_array(args);
        self.call(f, h, &[Value::object(t), this, list])
    }
    pub(crate) fn proxy_construct(&mut self, p: ObjId, args: Vec<Value>, new_target: Value) -> JsResult<Value> {
        let (h, t, f) = self.proxy_parts(p, names::CONSTRUCT)?;
        let nt = if new_target == Value::object(p) && f.is_nullish() { Value::object(t) } else { new_target };
        if f.is_nullish() {
            return self.construct(Value::object(t), &args, nt);
        }
        let list = self.new_array(args);
        let r = self.call(f, h, &[Value::object(t), list, nt])?;
        if !r.is_object() {
            return self.type_error("proxy [[Construct]] must return an object");
        }
        Ok(r)
    }

    // ---- descriptors ---------------------------------------------------

    /// `ToPropertyDescriptor`.
    pub(crate) fn to_descriptor(&mut self, v: Value) -> JsResult<Descriptor> {
        let Some(o) = v.as_object() else {
            let t = self.brief(v);
            return self.type_error(format!("Property description must be an object: {t}"));
        };
        let field = |vm: &mut Vm, name: StrId| -> JsResult<Option<Value>> {
            if vm.has_property(o, name.into())? { Ok(Some(vm.get(v, name.into())?)) } else { Ok(None) }
        };
        let enumerable = field(self, names::ENUMERABLE)?.map(|v| self.truthy(v));
        let configurable = field(self, names::CONFIGURABLE)?.map(|v| self.truthy(v));
        let value = field(self, names::VALUE)?;
        let writable = field(self, names::WRITABLE)?.map(|v| self.truthy(v));
        let get = field(self, names::GET)?;
        let set = field(self, names::SET)?;
        for (f, what) in [(get, "Getter"), (set, "Setter")] {
            if let Some(f) = f.filter(|f| !f.is_undefined()) {
                if !self.is_callable(f) {
                    let t = self.brief(f);
                    return self.type_error(format!("{what} must be a function: {t}"));
                }
            }
        }
        let d = Descriptor { value, get, set, writable, enumerable, configurable };
        if d.is_accessor() && d.is_data() {
            return self.type_error(
                "Invalid property descriptor. Cannot both specify accessors and a value or writable attribute",
            );
        }
        Ok(d)
    }
    /// `FromPropertyDescriptor`.
    #[allow(clippy::wrong_self_convention)]
    pub(crate) fn from_descriptor(&mut self, d: &Descriptor) -> Value {
        let o = self.new_object();
        let fields = [
            (names::VALUE, d.value),
            (names::WRITABLE, d.writable.map(Value::bool)),
            (names::GET, d.get),
            (names::SET, d.set),
            (names::ENUMERABLE, d.enumerable.map(Value::bool)),
            (names::CONFIGURABLE, d.configurable.map(Value::bool)),
        ];
        for (name, v) in fields {
            if let Some(v) = v {
                self.heap.define(o, name.into(), v, attr::ALL);
            }
        }
        Value::object(o)
    }
    pub(crate) fn describe_prop(&mut self, p: OwnProp) -> Value {
        let (e, c) = (Some(p.attrs & attr::E != 0), Some(p.attrs & attr::C != 0));
        let d = if p.attrs & attr::ACCESSOR != 0 {
            let (get, set) = self.accessor_parts(p.value);
            Descriptor { get: Some(get), set: Some(set), enumerable: e, configurable: c, ..Default::default() }
        } else {
            Descriptor {
                value: Some(p.value),
                writable: Some(p.attrs & attr::W != 0),
                enumerable: e,
                configurable: c,
                ..Default::default()
            }
        };
        self.from_descriptor(&d)
    }
}
