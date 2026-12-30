//! Property access with full semantics: accessors, proxies, host objects.

use super::*;
use crate::names;

impl Vm {
    /// Reads a property of any value.
    pub fn get(&mut self, v: Value, key: PropKey) -> JsResult<Value> {
        if let Some(o) = v.as_object() {
            return self.get_obj(o, key, v);
        }
        if let Some(s) = v.as_string() {
            if key == PropKey::from(names::LENGTH) {
                return Ok(Value::index(self.heap[s].len()));
            }
            if let PropKey::Index(i) = key {
                return Ok(match self.heap.view(s).get(i as usize) {
                    Some(u) => Value::string(self.heap.str_from_unit(u)),
                    None => Value::UNDEFINED,
                });
            }
        }
        match self.primitive_proto(v) {
            Some(p) => self.get_obj(p, key, v),
            None => self.nullish_access(v, key, "read", "reading"),
        }
    }

    #[cold]
    pub(crate) fn nullish_access<T>(&mut self, v: Value, key: PropKey, verb: &str, doing: &str) -> JsResult<T> {
        let what = if v.is_null() { "null" } else { "undefined" };
        let k = self.heap.key_to_string(key);
        self.type_error(format!("Cannot {verb} properties of {what} ({doing} '{k}')"))
    }

    pub fn get_obj(&mut self, o: ObjId, key: PropKey, receiver: Value) -> JsResult<Value> {
        let mut cur = o;
        loop {
            match &self.heap[cur].kind {
                Kind::Proxy(_) => return self.proxy_get(cur, key, receiver),
                Kind::Host(h) => {
                    let h = *h;
                    if let Some(hook) = self.host_classes[h.class as usize].get {
                        if let Some(v) = hook(self, h, key)? {
                            return Ok(v);
                        }
                    }
                }
                Kind::TypedArray(t) => {
                    if let PropKey::Index(i) = key {
                        let t = *t;
                        return Ok(self.heap.typed_get(&t, i as usize).unwrap_or(Value::UNDEFINED));
                    }
                }
                _ => {}
            }
            if let Some(p) = self.heap.get_own(cur, key) {
                return self.read_prop(p, receiver);
            }
            match self.heap.proto_of(cur) {
                Some(p) => cur = p,
                None => return Ok(Value::UNDEFINED),
            }
        }
    }

    /// The value of a found property, running its getter if it has one.
    pub(crate) fn read_prop(&mut self, p: OwnProp, receiver: Value) -> JsResult<Value> {
        if p.attrs & attr::ACCESSOR == 0 {
            if p.value.is_uninit() {
                return self.reference_error("Cannot access binding before initialization");
            }
            return Ok(p.value);
        }
        match self.accessor_parts(p.value) {
            (g, _) if g.is_undefined() => Ok(g),
            (g, _) => self.call(g, receiver, &[]),
        }
    }
    pub(crate) fn accessor_parts(&self, pair: Value) -> (Value, Value) {
        match pair.as_object().map(|o| &self.heap[o].kind) {
            Some(Kind::Accessor { get, set }) => (*get, *set),
            _ => (Value::UNDEFINED, Value::UNDEFINED),
        }
    }

    /// Reads a property by its (non-index) name.
    pub fn get_str(&mut self, v: Value, name: &str) -> JsResult<Value> {
        let key = self.heap.key(name);
        self.get(v, key)
    }

    /// `v[k]` for arbitrary keys.
    pub(crate) fn get_elem(&mut self, v: Value, k: Value) -> JsResult<Value> {
        if v.is_nullish() {
            let key = self.to_key(k)?;
            return self.nullish_access(v, key, "read", "reading");
        }
        let key = self.to_key(k)?;
        self.get(v, key)
    }

    /// Writes a property with strict-mode semantics.
    pub fn set(&mut self, target: Value, key: PropKey, val: Value) -> JsResult<()> {
        let o = match target.as_object() {
            Some(o) => o,
            None => match self.primitive_proto(target) {
                Some(p) => p,
                None => return self.nullish_access(target, key, "set", "setting"),
            },
        };
        if self.set_obj(o, key, val, target)? { Ok(()) } else { self.cannot_set(target, key) }
    }
    pub fn set_str(&mut self, target: Value, name: &str, val: Value) -> JsResult<()> {
        let key = self.heap.key(name);
        self.set(target, key, val)
    }

    #[cold]
    fn cannot_set<T>(&mut self, target: Value, key: PropKey) -> JsResult<T> {
        let k = self.heap.key_to_string(key);
        let Some(o) = target.as_object() else {
            let v = self.brief(target);
            let t = self.type_of(target);
            let t = self.heap.str_to_rust(t);
            return self.type_error(format!("Cannot create property '{k}' on {t} '{v}'"));
        };
        match self.heap.get_own(o, key) {
            Some(p) if p.attrs & attr::ACCESSOR == 0 => {
                let array = self.heap.array_len(o).is_some();
                let what = if array { "[object Array]" } else { "#<Object>" };
                self.type_error(format!("Cannot assign to read only property '{k}' of object '{what}'"))
            }
            None if !self.heap[o].has(flag::EXTENSIBLE) || self.heap.beyond_fixed_length(o, key) => {
                self.type_error(format!("Cannot add property {k}, object is not extensible"))
            }
            _ => self.type_error(format!("Cannot set property {k} of #<Object> which has only a getter")),
        }
    }

    /// `[[Set]]`. Returns false if the property cannot be written.
    pub fn set_obj(&mut self, o: ObjId, key: PropKey, val: Value, receiver: Value) -> JsResult<bool> {
        let mut cur = o;
        loop {
            match &self.heap[cur].kind {
                Kind::Proxy(_) => return self.proxy_set(cur, key, val, receiver),
                Kind::Host(h) => {
                    let h = *h;
                    if let Some(hook) = self.host_classes[h.class as usize].set {
                        if hook(self, h, key, val)? {
                            return Ok(true);
                        }
                    }
                }
                Kind::TypedArray(t) => {
                    if let PropKey::Index(i) = key {
                        let t = *t;
                        self.typed_set(&t, i as usize, val)?;
                        return Ok(true);
                    }
                }
                _ => {}
            }
            if let Some(p) = self.heap.get_own(cur, key) {
                if p.attrs & attr::ACCESSOR != 0 {
                    let (_, s) = self.accessor_parts(p.value);
                    if s.is_undefined() {
                        return Ok(false);
                    }
                    self.call(s, receiver, &[val])?;
                    return Ok(true);
                }
                if p.attrs & attr::W == 0 {
                    return Ok(false);
                }
                if receiver == Value::object(cur) {
                    if key == PropKey::from(names::LENGTH) && self.heap.array_len(cur).is_some() {
                        return self.define_own(cur, key, Descriptor { value: Some(val), ..Default::default() });
                    }
                    self.heap.define(cur, key, val, p.attrs);
                    return Ok(true);
                }
                break;
            }
            match self.heap.proto_of(cur) {
                Some(p) => cur = p,
                None => break,
            }
        }
        // The property goes on the receiver itself.
        let Some(r) = receiver.as_object() else { return Ok(false) };
        if r != o {
            if let Kind::Proxy(_) = self.heap[r].kind {
                return self.define_own(r, key, Descriptor::data(val, attr::ALL));
            }
            if let Some(p) = self.heap.get_own(r, key) {
                if p.attrs & attr::ACCESSOR != 0 || p.attrs & attr::W == 0 {
                    return Ok(false);
                }
                self.heap.define(r, key, val, p.attrs);
                return Ok(true);
            }
        }
        if !self.heap[r].has(flag::EXTENSIBLE) || self.heap.beyond_fixed_length(r, key) {
            return Ok(false);
        }
        self.heap.define(r, key, val, attr::ALL);
        Ok(true)
    }

    /// Redefines an array's `length`.
    fn define_length(&mut self, o: ObjId, d: Descriptor) -> JsResult<bool> {
        let new = match d.value {
            Some(v) => {
                let n = self.to_num(v)?;
                if n < 0.0 || n.fract() != 0.0 || n > u32::MAX as f64 {
                    return self.range_error("Invalid array length");
                }
                // The specification converts twice, which objects can observe.
                if v.is_object() {
                    self.to_num(v)?;
                }
                Some(n as u32)
            }
            None => None,
        };
        if d.is_accessor() || d.enumerable == Some(true) || d.configurable == Some(true) {
            return Ok(false);
        }
        let writable = self.heap.get_own(o, names::LENGTH.into()).is_some_and(|p| p.attrs & attr::W != 0);
        if !writable {
            return Ok(d.writable != Some(true) && new.is_none_or(|n| self.heap.array_len(o) == Some(n)));
        }
        let ok = new.is_none_or(|n| self.heap.set_array_len(o, n));
        if d.writable == Some(false) {
            self.heap.fix_length(o);
        }
        Ok(ok)
    }

    pub(crate) fn set_elem(&mut self, target: Value, k: Value, val: Value) -> JsResult<()> {
        if let (Some(o), Some(i)) = (target.as_object(), k.as_index()) {
            // Appending to and overwriting plain arrays.
            let ob = &self.heap[o];
            let open = ob.flags & (flag::FROZEN | flag::EXTENSIBLE) == flag::EXTENSIBLE;
            if open && matches!(ob.kind, Kind::Array(_)) {
                self.heap.define(o, PropKey::Index(i), val, attr::ALL);
                return Ok(());
            }
        }
        if target.is_nullish() {
            let key = self.to_key(k)?;
            return self.nullish_access(target, key, "set", "setting");
        }
        let key = self.to_key(k)?;
        self.set(target, key, val)
    }

    pub fn has_property(&mut self, o: ObjId, key: PropKey) -> JsResult<bool> {
        let mut cur = o;
        loop {
            match &self.heap[cur].kind {
                Kind::Proxy(_) => return self.proxy_has(cur, key),
                Kind::Host(h) => {
                    let h = *h;
                    if let Some(hook) = self.host_classes[h.class as usize].get {
                        if hook(self, h, key)?.is_some() {
                            return Ok(true);
                        }
                    }
                }
                Kind::TypedArray(t) => {
                    if let PropKey::Index(i) = key {
                        return Ok(i < self.heap.typed_len(t));
                    }
                }
                _ => {}
            }
            if self.heap.get_own(cur, key).is_some() {
                return Ok(true);
            }
            match self.heap.proto_of(cur) {
                Some(p) => cur = p,
                None => return Ok(false),
            }
        }
    }

    /// `[[Delete]]` with strict-mode failure.
    pub fn delete(&mut self, target: Value, key: PropKey) -> JsResult<()> {
        let o = if target.is_nullish() {
            return self.nullish_access(target, key, "delete", "deleting");
        } else {
            self.to_object(target)?
        };
        if self.delete_obj(o, key)? {
            return Ok(());
        }
        let k = self.heap.key_to_string(key);
        self.type_error(format!("Cannot delete property '{k}' of #<Object>"))
    }
    pub fn delete_obj(&mut self, o: ObjId, key: PropKey) -> JsResult<bool> {
        match &self.heap[o].kind {
            Kind::Proxy(_) => return self.proxy_delete(o, key),
            Kind::Host(h) => {
                let h = *h;
                if let Some(hook) = self.host_classes[h.class as usize].delete {
                    if let Some(r) = hook(self, h, key)? {
                        return Ok(r);
                    }
                }
            }
            _ => {}
        }
        Ok(self.heap.delete_own(o, key))
    }

    /// `[[GetOwnProperty]]`.
    pub fn get_own(&mut self, o: ObjId, key: PropKey) -> JsResult<Option<OwnProp>> {
        match &self.heap[o].kind {
            Kind::Proxy(_) => return self.proxy_get_own(o, key),
            Kind::Host(h) => {
                let h = *h;
                let class = self.host_classes[h.class as usize];
                // Only names the host lists are own properties.
                if let (Some(get), Some(keys)) = (class.get, class.keys) {
                    if keys(self, h).contains(&key) {
                        if let Some(value) = get(self, h, key)? {
                            return Ok(Some(OwnProp { value, attrs: attr::ALL }));
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(self.heap.get_own(o, key))
    }

    /// `[[OwnPropertyKeys]]`.
    pub fn own_keys(&mut self, o: ObjId) -> JsResult<Vec<PropKey>> {
        match &self.heap[o].kind {
            Kind::Proxy(_) => return self.proxy_own_keys(o),
            Kind::Host(h) => {
                let h = *h;
                if let Some(hook) = self.host_classes[h.class as usize].keys {
                    let mut k = hook(self, h);
                    let more = self.heap.own_keys(o);
                    k.extend(more);
                    return Ok(k);
                }
            }
            _ => {}
        }
        Ok(self.heap.own_keys(o))
    }

    /// Own enumerable string-keyed properties, as `Object.keys` sees them.
    pub fn enumerable_keys(&mut self, o: ObjId) -> JsResult<Vec<PropKey>> {
        let exotic = matches!(self.heap[o].kind, Kind::Proxy(_) | Kind::Host(_));
        let keys = self.own_keys(o)?;
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            if matches!(k, PropKey::Name(n) if n.is_symbol()) {
                continue;
            }
            let p = if exotic { self.get_own(o, k)? } else { self.heap.get_own(o, k) };
            if p.is_some_and(|p| p.attrs & attr::E != 0) {
                out.push(k);
            }
        }
        Ok(out)
    }

    pub fn proto_of(&mut self, o: ObjId) -> JsResult<Option<ObjId>> {
        if let Kind::Proxy(_) = self.heap[o].kind {
            return self.proxy_get_proto(o);
        }
        Ok(self.heap.proto_of(o))
    }
    pub fn set_proto_of(&mut self, o: ObjId, proto: Option<ObjId>) -> JsResult<bool> {
        if o == self.realm.object_proto {
            return Ok(proto.is_none());
        }
        if let Kind::Proxy(_) = self.heap[o].kind {
            return self.proxy_set_proto(o, proto);
        }
        if self.heap.proto_of(o) == proto {
            return Ok(true);
        }
        if !self.heap[o].has(flag::EXTENSIBLE) {
            return Ok(false);
        }
        let mut p = proto;
        while let Some(q) = p {
            if q == o {
                return Ok(false);
            }
            p = self.heap.proto_of(q);
        }
        self.heap.set_proto(o, proto);
        Ok(true)
    }
    pub(crate) fn is_extensible(&mut self, o: ObjId) -> JsResult<bool> {
        if let Kind::Proxy(_) = self.heap[o].kind {
            return self.proxy_is_extensible(o);
        }
        Ok(self.heap[o].has(flag::EXTENSIBLE))
    }
    pub(crate) fn prevent_extensions(&mut self, o: ObjId) -> JsResult<bool> {
        if let Kind::Proxy(_) = self.heap[o].kind {
            return self.proxy_prevent_extensions(o);
        }
        self.heap.restrict(o, false, false);
        Ok(true)
    }

    /// `[[DefineOwnProperty]]`. Returns false if the definition is rejected.
    pub fn define_own(&mut self, o: ObjId, key: PropKey, d: Descriptor) -> JsResult<bool> {
        match &self.heap[o].kind {
            Kind::Proxy(_) => return self.proxy_define(o, key, d),
            Kind::TypedArray(t) => {
                if let PropKey::Index(i) = key {
                    let t = *t;
                    let fixed = [d.writable, d.enumerable, d.configurable].contains(&Some(false));
                    if i >= self.heap.typed_len(&t) || d.is_accessor() || fixed {
                        return Ok(false);
                    }
                    if let Some(v) = d.value {
                        self.typed_set(&t, i as usize, v)?;
                    }
                    return Ok(true);
                }
            }
            _ => {}
        }
        if key == PropKey::from(names::LENGTH) && self.heap.array_len(o).is_some() {
            return self.define_length(o, d);
        }
        let bit = |v: Option<bool>, b: u8, old: u8| match v {
            Some(true) => b,
            Some(false) => 0,
            None => old & b,
        };
        let old = self.heap.get_own(o, key);
        let Some(old) = old else {
            if !self.heap[o].has(flag::EXTENSIBLE) || self.heap.beyond_fixed_length(o, key) {
                return Ok(false);
            }
            let flags = bit(d.enumerable, attr::E, 0) | bit(d.configurable, attr::C, 0);
            if d.is_accessor() {
                return self.define_accessor(o, key, d.get, d.set, flags);
            }
            let flags = flags | bit(d.writable, attr::W, 0);
            self.heap.define(o, key, d.value.unwrap_or(Value::UNDEFINED), flags);
            return Ok(true);
        };
        let was_accessor = old.attrs & attr::ACCESSOR != 0;
        if old.attrs & attr::C == 0 {
            if d.configurable == Some(true) || d.enumerable.is_some_and(|e| e != (old.attrs & attr::E != 0)) {
                return Ok(false);
            }
            if (d.is_accessor() && !was_accessor) || (d.is_data() && was_accessor) {
                return Ok(false);
            }
            if was_accessor {
                let (g, s) = self.accessor_parts(old.value);
                if d.get.is_some_and(|x| x != g) || d.set.is_some_and(|x| x != s) {
                    return Ok(false);
                }
            } else if old.attrs & attr::W == 0 {
                if d.writable == Some(true) {
                    return Ok(false);
                }
                if let Some(v) = d.value {
                    if !self.same_value(v, old.value) {
                        return Ok(false);
                    }
                }
            }
        }
        let flags = bit(d.enumerable, attr::E, old.attrs) | bit(d.configurable, attr::C, old.attrs);
        if d.is_accessor() {
            let (g, s) = if was_accessor { self.accessor_parts(old.value) } else { Default::default() };
            return self.define_accessor(o, key, d.get.or(Some(g)), d.set.or(Some(s)), flags);
        }
        if was_accessor && !d.is_data() {
            self.heap.define(o, key, old.value, flags | attr::ACCESSOR);
            return Ok(true);
        }
        let flags = flags | bit(d.writable, attr::W, if was_accessor { 0 } else { old.attrs });
        let value = d.value.unwrap_or(if was_accessor { Value::UNDEFINED } else { old.value });
        self.heap.define(o, key, value, flags);
        Ok(true)
    }

    pub(crate) fn define_accessor(
        &mut self,
        o: ObjId,
        key: PropKey,
        get: Option<Value>,
        set: Option<Value>,
        flags: u8,
    ) -> JsResult<bool> {
        let pair = self.accessor_pair(get.unwrap_or(Value::UNDEFINED), set.unwrap_or(Value::UNDEFINED));
        self.heap.define(o, key, pair, flags | attr::ACCESSOR);
        Ok(true)
    }

    /// `CreateDataPropertyOrThrow`.
    pub(crate) fn create_data(&mut self, o: ObjId, key: PropKey, v: Value) -> JsResult<()> {
        if self.define_own(o, key, Descriptor::data(v, attr::ALL))? {
            return Ok(());
        }
        let k = self.heap.key_to_string(key);
        self.type_error(format!("Cannot redefine property: {k}"))
    }

    // ---- private names -------------------------------------------------

    fn find_private(&mut self, o: ObjId, key: NameKey) -> Option<(ObjId, OwnProp)> {
        let mut cur = Some(o);
        while let Some(c) = cur {
            if let Some(p) = self.heap.get_own(c, PropKey::Name(key)) {
                return Some((c, p));
            }
            cur = self.heap.proto_of(c);
        }
        None
    }
    pub(crate) fn has_private(&mut self, v: Value, key: NameKey) -> JsResult<bool> {
        match v.as_object() {
            Some(o) => Ok(self.find_private(o, key).is_some()),
            None => self.type_error("Cannot use 'in' operator to search for a private field in a non-object"),
        }
    }
    pub(crate) fn get_private(&mut self, v: Value, key: NameKey) -> JsResult<Value> {
        if let Some((_, p)) = v.as_object().and_then(|o| self.find_private(o, key)) {
            if p.attrs & attr::ACCESSOR != 0 && self.accessor_parts(p.value).0.is_undefined() {
                let k = self.heap.key_to_string(PropKey::Name(key));
                return self.type_error(format!("'{k}' was defined without a getter"));
            }
            return self.read_prop(p, v);
        }
        let k = self.heap.key_to_string(PropKey::Name(key));
        self.type_error(format!("Cannot read private member {k} from an object whose class did not declare it"))
    }
    pub(crate) fn set_private(&mut self, target: Value, key: NameKey, val: Value) -> JsResult<()> {
        let found = target.as_object().and_then(|o| self.find_private(o, key));
        let k = self.heap.key_to_string(PropKey::Name(key));
        let Some((holder, p)) = found else {
            return self
                .type_error(format!("Cannot write private member {k} to an object whose class did not declare it"));
        };
        if p.attrs & attr::ACCESSOR != 0 {
            let (_, s) = self.accessor_parts(p.value);
            if s.is_undefined() {
                return self.type_error(format!("'{k}' was defined without a setter"));
            }
            self.call(s, target, &[val])?;
            return Ok(());
        }
        if p.attrs & attr::W == 0 || Value::object(holder) != target {
            return self.type_error(format!("Private method '{k}' is not writable"));
        }
        self.heap.define(holder, PropKey::Name(key), val, p.attrs);
        Ok(())
    }

    // ---- integer-indexed views -----------------------------------------

    /// Converts and stores an element; out-of-range writes are ignored.
    pub(crate) fn typed_set(&mut self, t: &TypedArray, i: usize, v: Value) -> JsResult<()> {
        let v = if t.ty.is_bigint() {
            let b = self.to_bigint(v)?;
            Value::bigint(b)
        } else {
            Value::double(self.to_num(v)?)
        };
        self.heap.typed_put(t, i, v);
        Ok(())
    }
    pub(crate) fn to_bigint(&mut self, v: Value) -> JsResult<BigId> {
        use crate::bigint::BigInt;
        let p = self.to_primitive(v, ops::Hint::Number)?;
        if let Some(b) = p.as_bigint() {
            return Ok(b);
        }
        let b = if p.is_bool() {
            Some(BigInt::from_i64(p.is_true() as i64))
        } else if let Some(s) = p.as_string() {
            let t = self.heap.str_to_rust(s);
            match BigInt::parse(&t) {
                Some(b) => Some(b),
                None => {
                    let e = self.throw(ErrorType::Syntax, &format!("Cannot convert {t} to a BigInt"));
                    return Err(e);
                }
            }
        } else {
            None
        };
        match b.map(|b| self.heap.new_bigint(b)).and_then(|v| v.as_bigint()) {
            Some(b) => Ok(b),
            None => {
                let t = self.brief(p);
                self.type_error(format!("Cannot convert {t} to a BigInt"))
            }
        }
    }
}

impl Default for Value {
    fn default() -> Value {
        Value::UNDEFINED
    }
}
