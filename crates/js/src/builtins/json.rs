//! `JSON`.

use super::*;
use crate::numconv;

pub(super) fn init(vm: &mut Vm) {
    let j = vm.new_object();
    vm.tag(j, "JSON");
    vm.set_global("JSON", Value::object(j));
    vm.methods(
        j,
        &[
            ("parse", 2, |vm, a| {
                let (s, f) = (a.get(vm, 0), a.get(vm, 1));
                let s = vm.to_str(s)?;
                let v = parse(vm, s)?;
                if !vm.is_callable(f) {
                    return Ok(v);
                }
                vm.protect(v);
                let holder = vm.new_object();
                vm.heap.define(holder, names::EMPTY.into(), v, attr::ALL);
                vm.protect(Value::object(holder));
                revive(vm, holder, names::EMPTY.into(), f, 0)
            }),
            ("stringify", 3, |vm, a| {
                let (v, r, s) = (a.get(vm, 0), a.get(vm, 1), a.get(vm, 2));
                stringify(vm, v, r, s)
            }),
        ],
    );
}

// ---- parsing ---------------------------------------------------------------

enum Open {
    Array(Vec<Value>),
    Object { shape: Option<ShapeId>, slots: Vec<Value>, key: PropKey, object: Option<ObjId> },
}

struct Parser<'a, T> {
    vm: &'a mut Vm,
    s: &'a [T],
    pos: usize,
    /// Recently used keys, by a cheap hash of their text.
    keys: Vec<Option<(StrId, PropKey)>>,
}

/// A code unit of the source text.
trait Unit: Copy + Into<u32> {
    fn view(s: &[Self]) -> StrView<'_>;
}
impl Unit for u8 {
    fn view(s: &[u8]) -> StrView<'_> {
        StrView::Latin1(s)
    }
}
impl Unit for u16 {
    fn view(s: &[u16]) -> StrView<'_> {
        StrView::Wide(s)
    }
}

pub fn parse(vm: &mut Vm, text: StrId) -> JsResult<Value> {
    match vm.heap.view(text) {
        StrView::Latin1(b) => {
            let b = b.to_vec();
            Parser { vm, s: &b, pos: 0, keys: vec![None; 64] }.document()
        }
        StrView::Wide(w) => {
            let w = w.to_vec();
            Parser { vm, s: &w, pos: 0, keys: vec![None; 64] }.document()
        }
    }
}

impl<T: Unit> Parser<'_, T> {
    #[inline(always)]
    fn peek(&self) -> u32 {
        self.s.get(self.pos).map_or(0, |&c| c.into())
    }
    #[inline(always)]
    fn skip_space(&mut self) {
        while matches!(self.peek(), 32 | 9 | 10 | 13) {
            self.pos += 1;
        }
    }
    #[cold]
    fn fail<R>(&mut self) -> JsResult<R> {
        let msg = match self.s.get(self.pos) {
            None => "Unexpected end of JSON input".to_owned(),
            Some(&c) => {
                let c = char::from_u32(c.into()).unwrap_or('\u{fffd}');
                let from = self.pos.saturating_sub(10);
                let to = (self.pos + 10).min(self.s.len());
                let near = T::view(&self.s[from..to]).to_rust();
                let line = self.s[..self.pos].iter().filter(|&&c| c.into() == 10).count() + 1;
                let col = self.pos - self.s[..self.pos].iter().rposition(|&c| c.into() == 10).map_or(0, |i| i + 1) + 1;
                format!(
                    "Unexpected token '{c}', near \"{near}\" at position {} (line {line} column {col}) is not valid JSON",
                    self.pos
                )
            }
        };
        Err(self.vm.throw(ErrorType::Syntax, &msg))
    }

    fn document(mut self) -> JsResult<Value> {
        let mut open: Vec<Open> = Vec::new();
        'value: loop {
            self.skip_space();
            let mut v = match self.peek() {
                0x7b => {
                    self.pos += 1;
                    self.skip_space();
                    if self.peek() == 0x7d {
                        self.pos += 1;
                        Value::object(self.vm.new_object())
                    } else {
                        let key = self.key()?;
                        let shape = Some(self.vm.object_shape);
                        open.push(Open::Object { shape, slots: Vec::new(), key, object: None });
                        continue;
                    }
                }
                0x5b => {
                    self.pos += 1;
                    self.skip_space();
                    if self.peek() == 0x5d {
                        self.pos += 1;
                        self.vm.new_array(Vec::new())
                    } else {
                        open.push(Open::Array(Vec::new()));
                        continue;
                    }
                }
                0x22 => {
                    let s = self.string()?;
                    Value::string(s)
                }
                0x2d | 0x30..=0x39 => self.number()?,
                0x74 => self.word("true", Value::TRUE)?,
                0x66 => self.word("false", Value::FALSE)?,
                0x6e => self.word("null", Value::NULL)?,
                _ => return self.fail(),
            };
            // Attach the value, closing as many containers as end here.
            loop {
                self.skip_space();
                let c = self.peek();
                match open.last_mut() {
                    None => {
                        return if self.pos < self.s.len() { self.fail() } else { Ok(v) };
                    }
                    Some(Open::Array(items)) => {
                        items.push(v);
                        match c {
                            0x2c => {
                                self.pos += 1;
                                continue 'value;
                            }
                            0x5d => {
                                self.pos += 1;
                                let Some(Open::Array(items)) = open.pop() else { return self.fail() };
                                v = self.vm.new_array(items);
                            }
                            _ => return self.fail(),
                        }
                    }
                    Some(Open::Object { shape, slots, key, object }) => {
                        add_member(self.vm, shape, slots, object, *key, v);
                        match c {
                            0x2c => {
                                self.pos += 1;
                                self.skip_space();
                                let k = self.key()?;
                                if let Some(Open::Object { key, .. }) = open.last_mut() {
                                    *key = k;
                                }
                                continue 'value;
                            }
                            0x7d => {
                                self.pos += 1;
                                let Some(Open::Object { shape, slots, object, .. }) = open.pop() else {
                                    return self.fail();
                                };
                                v = Value::object(finish_object(self.vm, shape, slots, object));
                            }
                            _ => return self.fail(),
                        }
                    }
                }
            }
        }
    }

    fn word(&mut self, w: &str, v: Value) -> JsResult<Value> {
        for c in w.bytes() {
            if self.peek() != c as u32 {
                return self.fail();
            }
            self.pos += 1;
        }
        Ok(v)
    }

    fn number(&mut self) -> JsResult<Value> {
        let start = self.pos;
        let negative = self.peek() == 0x2d;
        if negative {
            self.pos += 1;
        }
        let int_start = self.pos;
        let mut n = 0u64;
        while let c @ 0x30..=0x39 = self.peek() {
            n = n.wrapping_mul(10).wrapping_add((c - 0x30) as u64);
            self.pos += 1;
        }
        let len = self.pos - int_start;
        if len == 0 || (len > 1 && self.s[int_start].into() == 0x30) {
            if len > 1 {
                self.pos = int_start + 1;
            }
            return self.fail();
        }
        let mut frac = 0usize;
        if self.peek() == 0x2e {
            self.pos += 1;
            let at = self.pos;
            while let c @ 0x30..=0x39 = self.peek() {
                n = n.wrapping_mul(10).wrapping_add((c - 0x30) as u64);
                self.pos += 1;
            }
            frac = self.pos - at;
            if frac == 0 {
                return self.fail();
            }
        }
        let exp = matches!(self.peek(), 0x65 | 0x45);
        if exp {
            self.pos += 1;
            if matches!(self.peek(), 0x2b | 0x2d) {
                self.pos += 1;
            }
            let at = self.pos;
            while matches!(self.peek(), 0x30..=0x39) {
                self.pos += 1;
            }
            if self.pos == at {
                return self.fail();
            }
        }
        // Up to 15 digits and a small power of ten are exact in a double, so a
        // single division rounds correctly.
        const POW10: [f64; 16] = [1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15];
        if !exp && len + frac <= 15 {
            let d = n as f64 / POW10[frac];
            return Ok(Value::num(if negative { -d } else { d }));
        }
        let text: String = self.s[start..self.pos].iter().map(|&c| c.into() as u8 as char).collect();
        Ok(Value::num(text.parse().unwrap_or(f64::NAN)))
    }

    /// End of the plain run of characters starting at `pos`.
    #[inline]
    fn plain_run(&self) -> usize {
        let rest = &self.s[self.pos..];
        self.pos + rest.iter().position(|&c| matches!(c.into(), 0x22 | 0x5c | 0..=0x1f)).unwrap_or(rest.len())
    }

    fn string(&mut self) -> JsResult<StrId> {
        self.pos += 1;
        let start = self.pos;
        self.pos = self.plain_run();
        if self.peek() == 0x22 {
            let v = T::view(&self.s[start..self.pos]);
            self.pos += 1;
            return Ok(self.vm.heap.str_from_view_owned(v));
        }
        let mut buf = StrBuf::new();
        buf.push_view(T::view(&self.s[start..self.pos]));
        loop {
            match self.peek() {
                0x22 => {
                    self.pos += 1;
                    return Ok(self.vm.heap.str_from_buf(buf));
                }
                0x5c => {
                    self.pos += 1;
                    let c = self.peek();
                    let u = match char::from_u32(c).unwrap_or(' ') {
                        '"' | '\\' | '/' => c as u16,
                        'b' => 8,
                        'f' => 12,
                        'n' => 10,
                        'r' => 13,
                        't' => 9,
                        'u' => {
                            let mut u = 0;
                            for _ in 0..4 {
                                self.pos += 1;
                                match char::from_u32(self.peek()).and_then(|c| c.to_digit(16)) {
                                    Some(d) => u = u << 4 | d,
                                    None => return self.fail(),
                                }
                            }
                            u as u16
                        }
                        _ => return self.fail(),
                    };
                    self.pos += 1;
                    buf.push_unit(u);
                }
                0..=0x1f => return self.fail(),
                _ => {
                    let end = self.plain_run();
                    buf.push_view(T::view(&self.s[self.pos..end]));
                    self.pos = end;
                }
            }
        }
    }

    /// A member name and the colon after it.
    fn key(&mut self) -> JsResult<PropKey> {
        if self.peek() != 0x22 {
            return self.fail();
        }
        let start = self.pos + 1;
        self.pos = start;
        let end = self.plain_run();
        let key = if end < self.s.len() && self.s[end].into() == 0x22 {
            let text = &self.s[start..end];
            self.pos = end + 1;
            let edge = |i: usize| text.get(i).map_or(0, |&c| c.into()) as usize;
            let h = (text.len() * 7 + edge(0) * 31 + edge(text.len().wrapping_sub(1)) * 5 + edge(text.len() / 2)) & 63;
            match self.keys[h] {
                Some((s, k)) if self.vm.heap[s].view() == T::view(text) => k,
                _ => {
                    let s = self.vm.heap.intern_view(T::view(text));
                    let k = self.vm.heap.key_from_str(s);
                    self.keys[h] = Some((s, k));
                    k
                }
            }
        } else {
            self.pos = start - 1;
            let s = self.string()?;
            self.vm.heap.key_from_str(s)
        };
        self.skip_space();
        if self.peek() != 0x3a {
            return self.fail();
        }
        self.pos += 1;
        Ok(key)
    }
}

/// Adds a member to an object being read. As long as keys are new names the
/// object exists only as a shape and its slots.
fn add_member(
    vm: &mut Vm,
    shape: &mut Option<ShapeId>,
    slots: &mut Vec<Value>,
    object: &mut Option<ObjId>,
    key: PropKey,
    v: Value,
) {
    if let (Some(s), PropKey::Name(n)) = (*shape, key) {
        if let Some((i, _)) = vm.heap[s].find(n) {
            slots[i] = v;
            return;
        }
        if let Some(next) = vm.heap.shape_with(s, n, attr::ALL) {
            *shape = Some(next);
            slots.push(v);
            return;
        }
    }
    let o = *object.get_or_insert_with(|| {
        let mut o = Object::new(shape.take().unwrap_or(vm.object_shape), Kind::Ordinary);
        o.slots = std::mem::take(slots);
        vm.heap.alloc(o)
    });
    *shape = None;
    vm.heap.define(o, key, v, attr::ALL);
}

fn finish_object(vm: &mut Vm, shape: Option<ShapeId>, slots: Vec<Value>, object: Option<ObjId>) -> ObjId {
    match (object, shape) {
        (Some(o), _) => o,
        (None, shape) => {
            let mut o = Object::new(shape.unwrap_or(vm.object_shape), Kind::Ordinary);
            o.slots = slots;
            vm.heap.alloc(o)
        }
    }
}

const MAX_DEPTH: usize = 1000;

fn too_deep<T>(vm: &mut Vm) -> JsResult<T> {
    vm.range_error("Maximum call stack size exceeded")
}

fn revive(vm: &mut Vm, holder: ObjId, key: PropKey, f: Value, depth: usize) -> JsResult<Value> {
    if depth > MAX_DEPTH || crate::stack::is_low() {
        return too_deep(vm);
    }
    let v = vm.get(Value::object(holder), key)?;
    if let Some(o) = v.as_object() {
        let keys = if super::array::is_array(vm, v) {
            (0..vm.length_of(v)? as u32).map(PropKey::Index).collect()
        } else {
            vm.enumerable_keys(o)?
        };
        for k in keys {
            let r = revive(vm, o, k, f, depth + 1)?;
            if r.is_undefined() {
                vm.delete_obj(o, k)?;
            } else {
                vm.define_own(o, k, Descriptor::data(r, attr::ALL))?;
            }
        }
    }
    let k = vm.heap.key_to_value(key);
    vm.call_open(f, Value::object(holder), &[k, v])
}

// ---- writing ---------------------------------------------------------------

struct Writer {
    out: StrBuf,
    /// Function called with each key and value.
    replacer: Value,
    /// Only these properties are written.
    keys: Option<Vec<PropKey>>,
    gap: String,
    indent: String,
    stack: Vec<ObjId>,
    /// Shapes of objects without `toJSON`, as long as no prototype changes.
    plain: [ShapeId; 4],
    epoch: u32,
}

pub fn stringify(vm: &mut Vm, v: Value, replacer: Value, space: Value) -> JsResult<Value> {
    let mut w = Writer {
        out: StrBuf::new(),
        replacer: Value::UNDEFINED,
        keys: None,
        gap: String::new(),
        indent: String::new(),
        stack: Vec::new(),
        plain: [ShapeId(u32::MAX); 4],
        epoch: 0,
    };
    if vm.is_callable(replacer) {
        w.replacer = replacer;
    } else if super::array::is_array(vm, replacer) {
        let mut keys = Vec::new();
        for k in vm.list_from_array_like(replacer)? {
            let wrapped = match k.as_object().map(|o| &vm.heap[o].kind) {
                Some(Kind::Primitive(p)) => p.is_string() || p.is_number(),
                _ => false,
            };
            if k.is_string() || k.is_number() || wrapped {
                let k = Value::string(vm.to_str(k)?);
                let k = vm.to_key(k)?;
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        w.keys = Some(keys);
    }
    let space = match space.as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::Primitive(p)) if p.is_number() => Value::num(vm.to_num(space)?),
        Some(Kind::Primitive(p)) if p.is_string() => Value::string(vm.to_str(space)?),
        _ => space,
    };
    if space.is_number() {
        w.gap = " ".repeat(vm.to_integer(space)?.clamp(0.0, 10.0) as usize);
    } else if space.is_string() {
        w.gap = vm.to_text(space)?.chars().take(10).collect();
    }
    let mut holder = Value::UNDEFINED;
    if !w.replacer.is_undefined() {
        let h = vm.new_object();
        vm.heap.define(h, names::EMPTY.into(), v, attr::ALL);
        holder = Value::object(h);
        vm.protect(holder);
    }
    if !w.value(vm, holder, names::EMPTY.into(), v)? {
        return Ok(Value::UNDEFINED);
    }
    vm.heap.charge(w.out.len());
    Ok(Value::string(vm.heap.str_from_buf(w.out)))
}

/// Appends a string literal.
pub(super) fn quote(out: &mut StrBuf, v: StrView<'_>) {
    out.push_unit(b'"' as u16);
    let mut from = 0;
    let special = |u: u16| u < 0x20 || u == 0x22 || u == 0x5c || (0xd800..0xe000).contains(&u);
    let mut i = 0;
    let n = v.len();
    while i < n {
        // Skip ahead to something that needs escaping.
        i = match v {
            StrView::Latin1(b) => b[i..].iter().position(|&u| special(u as u16)).map_or(n, |k| i + k),
            StrView::Wide(w) => w[i..].iter().position(|&u| special(u)).map_or(n, |k| i + k),
        };
        if i >= n {
            break;
        }
        let u = v.at(i);
        if (0xd800..0xe000).contains(&u) && v.code_point_at(i).1 == 2 {
            i += 2;
            continue;
        }
        out.push_view(v.slice(from, i));
        match u {
            0x22 => out.push_str("\\\""),
            0x5c => out.push_str("\\\\"),
            8 => out.push_str("\\b"),
            9 => out.push_str("\\t"),
            10 => out.push_str("\\n"),
            12 => out.push_str("\\f"),
            13 => out.push_str("\\r"),
            _ => out.push_str(&format!("\\u{u:04x}")),
        }
        i += 1;
        from = i;
    }
    out.push_view(v.slice(from, n));
    out.push_unit(b'"' as u16);
}

impl Writer {
    /// Writes a value; returns false if it has no JSON form.
    fn value(&mut self, vm: &mut Vm, holder: Value, key: PropKey, mut v: Value) -> JsResult<bool> {
        if (v.is_object() || v.is_bigint()) && !self.is_plain(vm, v) {
            let f = vm.get(v, names::TO_JSON.into())?;
            if vm.is_callable(f) {
                let k = vm.heap.key_to_value(key);
                v = vm.call(f, v, &[k])?;
            }
        }
        if !self.replacer.is_undefined() {
            let k = vm.heap.key_to_value(key);
            v = vm.call(self.replacer, holder, &[k, v])?;
        }
        if v.is_int() {
            self.out.push_int(v.as_int());
            return Ok(true);
        }
        if let Some(s) = v.as_string() {
            quote(&mut self.out, vm.heap.view(s));
            return Ok(true);
        }
        if v.is_double() {
            let d = v.as_num();
            if d.is_finite() {
                self.out.push_view(StrView::Latin1(numconv::NumberText::new(d).as_bytes()));
            } else {
                self.out.push_str("null");
            }
            return Ok(true);
        }
        let Some(o) = v.as_object() else {
            if v.is_bigint() {
                return vm.type_error("Do not know how to serialize a BigInt");
            }
            let s = if v.is_null() {
                "null"
            } else if v.is_true() {
                "true"
            } else if v.is_bool() {
                "false"
            } else {
                return Ok(false);
            };
            self.out.push_str(s);
            return Ok(true);
        };
        if let Kind::Primitive(p) = vm.heap[o].kind {
            let p = if p.is_number() {
                Value::num(vm.to_num(v)?)
            } else if p.is_string() {
                Value::string(vm.to_str(v)?)
            } else {
                p
            };
            let saved = std::mem::replace(&mut self.replacer, Value::UNDEFINED);
            let r = self.value(vm, holder, key, p);
            self.replacer = saved;
            return r;
        }
        if vm.heap[o].is_callable() {
            return Ok(false);
        }
        if self.stack.contains(&o) {
            let message = self.circular(vm, o, key);
            return vm.type_error(message);
        }
        if self.stack.len() >= MAX_DEPTH || crate::stack::is_low() {
            return too_deep(vm);
        }
        self.stack.push(o);
        let outer = self.indent.len();
        self.indent.push_str(&self.gap.clone());
        if super::array::is_array(vm, v) {
            self.array(vm, o, outer)?;
        } else {
            self.object(vm, o, outer)?;
        }
        self.indent.truncate(outer);
        self.stack.pop();
        if self.out.len() > crate::string::MAX_LEN {
            return vm.range_error("Invalid string length");
        }
        Ok(true)
    }

    /// Whether an ordinary object has no `toJSON`; keeps in mind what it has found out.
    fn is_plain(&mut self, vm: &Vm, v: Value) -> bool {
        let Some(o) = v.as_object().map(|o| &vm.heap[o]) else { return false };
        if !matches!(o.kind, Kind::Ordinary | Kind::Array(_)) {
            return false;
        }
        if self.epoch != vm.heap.proto_epoch {
            self.epoch = vm.heap.proto_epoch;
            self.plain = [ShapeId(u32::MAX); 4];
        }
        if self.plain.contains(&o.shape) {
            return true;
        }
        let r = &vm.realm;
        let proto = vm.heap[o.shape].proto;
        let has = |s: ShapeId| vm.heap[s].find(NameKey::from_interned(names::TO_JSON)).is_some();
        let above = [r.object_proto, r.array_proto];
        let is_plain =
            proto.is_none_or(|p| above.contains(&p)) && !has(o.shape) && !above.iter().any(|p| has(vm.heap[*p].shape));
        if is_plain {
            self.plain.rotate_right(1);
            self.plain[0] = o.shape;
        }
        is_plain
    }

    fn circular(&self, vm: &mut Vm, o: ObjId, key: PropKey) -> String {
        let name = |vm: &mut Vm, o: ObjId| {
            let c = vm.get(Value::object(o), names::CONSTRUCTOR.into()).unwrap_or(Value::UNDEFINED);
            let n = vm.get(c, names::NAME.into()).unwrap_or(Value::UNDEFINED);
            n.as_string().map_or("Object".into(), |s| vm.heap.str_to_rust(s))
        };
        let c = name(vm, o);
        let k = match key {
            PropKey::Index(i) => format!("index {i}"),
            _ => format!("property '{}'", vm.heap.key_to_string(key)),
        };
        format!(
            "Converting circular structure to JSON\n    --> starting at object with constructor '{c}'\n    --- {k} closes the circle"
        )
    }

    fn newline(&mut self, len: usize) {
        if !self.gap.is_empty() {
            self.out.push_unit(10);
            self.out.push_str(&self.indent[..len]);
        }
    }

    fn array(&mut self, vm: &mut Vm, o: ObjId, outer: usize) -> JsResult<()> {
        let n = vm.length_of(Value::object(o))? as usize;
        self.out.push_unit(b'[' as u16);
        for i in 0..n {
            if i > 0 {
                self.out.push_unit(b',' as u16);
            }
            self.newline(self.indent.len());
            let v = match &vm.heap[o].kind {
                Kind::Array(_) => super::array::elem(vm, o, i)?,
                _ => vm.get(Value::object(o), PropKey::Index(i as u32))?,
            };
            if !self.value(vm, Value::object(o), PropKey::Index(i as u32), v)? {
                self.out.push_str("null");
            }
        }
        if n > 0 {
            self.newline(outer);
        }
        self.out.push_unit(b']' as u16);
        Ok(())
    }

    fn object(&mut self, vm: &mut Vm, o: ObjId, outer: usize) -> JsResult<()> {
        let is_ordinary = matches!(vm.heap[o].kind, Kind::Ordinary) && !vm.heap[vm.heap[o].shape].unique;
        if self.keys.is_none() && self.replacer.is_undefined() && is_ordinary {
            return self.ordinary(vm, o, outer);
        }
        let keys = match &self.keys {
            Some(k) => k.clone(),
            None => vm.enumerable_keys(o)?,
        };
        self.out.push_unit(b'{' as u16);
        let mut first = true;
        for k in keys {
            let v = vm.get(Value::object(o), k)?;
            self.member(vm, o, k, v, &mut first)?;
        }
        if !first {
            self.newline(outer);
        }
        self.out.push_unit(b'}' as u16);
        Ok(())
    }

    /// The same without looking up each property.
    fn ordinary(&mut self, vm: &mut Vm, o: ObjId, outer: usize) -> JsResult<()> {
        let shape = vm.heap[o].shape;
        self.out.push_unit(b'{' as u16);
        let mut first = true;
        for i in 0..vm.heap[shape].props.len() {
            let p = &vm.heap[shape].props[i];
            let (key, attrs, is_live) = (p.key, p.attrs, p.is_live());
            if !is_live || attrs & attr::E == 0 || key.is_symbol() {
                continue;
            }
            // Getters and `toJSON` can change the object meanwhile.
            let v = if attrs & attr::ACCESSOR == 0 && vm.heap[o].shape == shape {
                vm.heap[o].slots[i]
            } else {
                vm.get(Value::object(o), PropKey::Name(key))?
            };
            self.member(vm, o, PropKey::Name(key), v, &mut first)?;
        }
        if !first {
            self.newline(outer);
        }
        self.out.push_unit(b'}' as u16);
        Ok(())
    }

    fn member(&mut self, vm: &mut Vm, o: ObjId, k: PropKey, v: Value, first: &mut bool) -> JsResult<()> {
        // Undefined values are by far the most common omission.
        if v.is_undefined() && self.replacer.is_undefined() {
            return Ok(());
        }
        let start = self.out.len();
        if !*first {
            self.out.push_unit(b',' as u16);
        }
        self.newline(self.indent.len());
        let name = vm.heap.key_to_value(k);
        if let Some(s) = name.as_string() {
            quote(&mut self.out, vm.heap.view(s));
        }
        self.out.push_str(if self.gap.is_empty() { ":" } else { ": " });
        if self.value(vm, Value::object(o), k, v)? {
            *first = false;
        } else {
            self.out.truncate(start);
        }
        Ok(())
    }
}
