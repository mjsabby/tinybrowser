//! Type conversion and operators: the slow paths behind the interpreter.

use super::*;
use crate::bigint::BigInt;
use crate::names::{self, sym};
use crate::numconv;
use crate::string::{StrBuf, StrView};
use std::cmp::Ordering;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    Default,
    Number,
    String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Arith {
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
}

/// `Math.pow` semantics, which differ from IEEE for a base of ±1.
pub(crate) fn js_pow(a: f64, b: f64) -> f64 {
    if b.is_nan() || (a.abs() == 1.0 && b.is_infinite()) {
        return f64::NAN;
    }
    // Multiplying again and again would not be exact, not even for powers of ten.
    if b == 2.0 { a * a } else { a.powf(b) }
}

fn number_op(op: Arith, a: f64, b: f64) -> Value {
    use numconv::{to_int32, to_uint32};
    match op {
        Arith::Sub => Value::double(a - b),
        Arith::Mul => Value::double(a * b),
        Arith::Div => Value::double(a / b),
        Arith::Mod => Value::double(a % b),
        Arith::Exp => Value::num(js_pow(a, b)),
        Arith::BitAnd => Value::int(to_int32(a) & to_int32(b)),
        Arith::BitOr => Value::int(to_int32(a) | to_int32(b)),
        Arith::BitXor => Value::int(to_int32(a) ^ to_int32(b)),
        Arith::Shl => Value::int(to_int32(a).wrapping_shl(to_uint32(b) & 31)),
        Arith::Shr => Value::int(to_int32(a) >> (to_uint32(b) & 31)),
        Arith::UShr => Value::uint(to_uint32(a) >> (to_uint32(b) & 31)),
    }
}

impl Vm {
    // ---- conversions ---------------------------------------------------

    #[inline]
    pub fn truthy(&self, v: Value) -> bool {
        if v.is_bool() {
            return v.is_true();
        }
        if v.is_int() {
            return v.as_int() != 0;
        }
        if v.is_double() {
            let d = v.as_num();
            return d != 0.0 && !d.is_nan();
        }
        if let Some(s) = v.as_string() {
            return !self.heap[s].is_empty();
        }
        if let Some(b) = v.as_bigint() {
            return !self.heap[b].is_zero();
        }
        !v.is_nullish()
    }

    pub fn type_of(&self, v: Value) -> StrId {
        if v.is_number() {
            names::NUMBER
        } else if v.is_string() {
            names::STRING
        } else if let Some(o) = v.as_object() {
            if self.heap[o].is_callable() { names::FUNCTION } else { names::OBJECT }
        } else if v.is_undefined() {
            names::UNDEFINED
        } else if v.is_null() {
            names::OBJECT
        } else if v.is_bool() {
            names::BOOLEAN
        } else if v.is_symbol() {
            names::SYMBOL
        } else {
            names::BIGINT
        }
    }

    pub fn is_callable(&self, v: Value) -> bool {
        v.as_object().is_some_and(|o| self.heap[o].is_callable())
    }

    pub fn to_primitive(&mut self, v: Value, hint: Hint) -> JsResult<Value> {
        let Some(o) = v.as_object() else { return Ok(v) };
        if let Kind::Date(t) = self.heap[o].kind {
            // Dates are compared and subtracted all the time.
            if hint == Hint::Number && self.heap.named_count(o) == 0 && self.intrinsics_intact() {
                return Ok(Value::num(t));
            }
        }
        let exotic = self.get(v, sym::TO_PRIMITIVE.into())?;
        if !exotic.is_nullish() {
            let h = match hint {
                Hint::Default => names::DEFAULT,
                Hint::Number => names::NUMBER,
                Hint::String => names::STRING,
            };
            let r = self.call(exotic, v, &[Value::string(h)])?;
            if r.is_object() {
                return self.type_error("Cannot convert object to primitive value");
            }
            return Ok(r);
        }
        self.ordinary_to_primitive(v, hint)
    }
    pub(crate) fn ordinary_to_primitive(&mut self, v: Value, hint: Hint) -> JsResult<Value> {
        let order = if hint == Hint::String {
            [names::TO_STRING, names::VALUE_OF]
        } else {
            [names::VALUE_OF, names::TO_STRING]
        };
        for m in order {
            let f = self.get(v, m.into())?;
            if self.is_callable(f) {
                let r = self.call(f, v, &[])?;
                if !r.is_object() {
                    return Ok(r);
                }
            }
        }
        self.type_error("Cannot convert object to primitive value")
    }

    /// `ToNumeric`: a number or a BigInt.
    pub fn to_numeric(&mut self, v: Value) -> JsResult<Value> {
        if v.is_number() || v.is_bigint() {
            return Ok(v);
        }
        let p = self.to_primitive(v, Hint::Number)?;
        if p.is_bigint() {
            return Ok(p);
        }
        Ok(Value::num(self.prim_to_num(p)?))
    }

    #[inline]
    pub fn to_num(&mut self, v: Value) -> JsResult<f64> {
        if v.is_number() {
            return Ok(v.as_num());
        }
        self.to_num_slow(v)
    }
    fn to_num_slow(&mut self, v: Value) -> JsResult<f64> {
        let p = self.to_primitive(v, Hint::Number)?;
        self.prim_to_num(p)
    }
    fn prim_to_num(&mut self, p: Value) -> JsResult<f64> {
        if p.is_number() {
            return Ok(p.as_num());
        }
        if let Some(s) = p.as_string() {
            return Ok(numconv::string_to_number(self.heap.view(s)));
        }
        if p.is_undefined() {
            return Ok(f64::NAN);
        }
        if p.is_symbol() {
            return self.type_error("Cannot convert a Symbol value to a number");
        }
        if p.is_bigint() {
            return self.type_error("Cannot convert a BigInt value to a number");
        }
        Ok(p.is_true() as u8 as f64)
    }
    pub fn to_int32(&mut self, v: Value) -> JsResult<i32> {
        if v.is_int() { Ok(v.as_int()) } else { Ok(numconv::to_int32(self.to_num(v)?)) }
    }
    pub fn to_uint32(&mut self, v: Value) -> JsResult<u32> {
        Ok(self.to_int32(v)? as u32)
    }
    /// `ToIntegerOrInfinity`.
    pub fn to_integer(&mut self, v: Value) -> JsResult<f64> {
        if v.is_int() { Ok(v.as_int() as f64) } else { Ok(numconv::to_integer(self.to_num(v)?)) }
    }
    pub fn to_length(&mut self, v: Value) -> JsResult<f64> {
        Ok(self.to_integer(v)?.clamp(0.0, 9007199254740991.0))
    }
    /// Resolves a relative index argument (`slice`, `at`…) against a length.
    pub(crate) fn relative_index(&mut self, v: Value, len: f64, default: f64) -> JsResult<f64> {
        if v.is_undefined() {
            return Ok(default);
        }
        let i = self.to_integer(v)?;
        Ok(if i < 0.0 { (len + i).max(0.0) } else { i.min(len) })
    }

    /// The canonical string of a number.
    pub fn num_to_str(&mut self, v: Value) -> StrId {
        if v.is_int() {
            let i = v.as_int();
            if (0..10).contains(&i) {
                return self.heap.str_from_unit(b'0' as u16 + i as u16);
            }
            let mut buf = [0u8; 11];
            let mut at = buf.len();
            let mut n = i.unsigned_abs();
            while n > 0 {
                at -= 1;
                buf[at] = b'0' + (n % 10) as u8;
                n /= 10;
            }
            if i < 0 {
                at -= 1;
                buf[at] = b'-';
            }
            return self.heap.str_from_view_owned(StrView::Latin1(&buf[at..]));
        }
        let s = numconv::NumberText::new(v.as_num());
        self.heap.str_from_view_owned(StrView::Latin1(s.as_bytes()))
    }

    #[inline]
    pub fn to_str(&mut self, v: Value) -> JsResult<StrId> {
        match v.as_string() {
            Some(s) => Ok(s),
            None => self.to_str_slow(v),
        }
    }
    fn to_str_slow(&mut self, v: Value) -> JsResult<StrId> {
        if v.is_number() {
            return Ok(self.num_to_str(v));
        }
        if v.is_object() {
            let p = self.to_primitive(v, Hint::String)?;
            return self.to_str(p);
        }
        if v.is_symbol() {
            return self.type_error("Cannot convert a Symbol value to a string");
        }
        if let Some(b) = v.as_bigint() {
            let s = self.heap[b].to_string_radix(10);
            return Ok(self.heap.new_str(&s));
        }
        Ok(if v.is_undefined() {
            names::UNDEFINED
        } else if v.is_null() {
            names::NULL
        } else if v.is_true() {
            names::TRUE
        } else {
            names::FALSE
        })
    }
    /// Converts to a Rust string.
    pub fn to_text(&mut self, v: Value) -> JsResult<String> {
        let s = self.to_str(v)?;
        Ok(self.heap.str_to_rust(s))
    }

    pub fn to_key(&mut self, v: Value) -> JsResult<PropKey> {
        if let Some(i) = v.as_index() {
            return Ok(PropKey::Index(i));
        }
        if let Some(s) = v.as_string() {
            return Ok(self.heap.key_from_str(s));
        }
        if let Some(s) = v.as_symbol() {
            return Ok(s.into());
        }
        let p = self.to_primitive(v, Hint::String)?;
        if p.is_symbol() {
            return self.to_key(p);
        }
        let s = self.to_str(p)?;
        Ok(self.heap.key_from_str(s))
    }

    /// The object whose properties a primitive value exposes.
    pub(crate) fn primitive_proto(&self, v: Value) -> Option<ObjId> {
        let r = &self.realm;
        if v.is_string() {
            Some(r.string_proto)
        } else if v.is_number() {
            Some(r.number_proto)
        } else if v.is_bool() {
            Some(r.boolean_proto)
        } else if v.is_symbol() {
            Some(r.symbol_proto)
        } else if v.is_bigint() {
            Some(r.bigint_proto)
        } else {
            None
        }
    }

    pub fn to_object(&mut self, v: Value) -> JsResult<ObjId> {
        if let Some(o) = v.as_object() {
            return Ok(o);
        }
        match self.primitive_proto(v) {
            Some(p) => Ok(self.heap.new_object(Some(p), Kind::Primitive(v))),
            None => self.type_error("Cannot convert undefined or null to object"),
        }
    }

    // ---- equality and ordering -----------------------------------------

    #[inline]
    pub fn strict_eq(&mut self, a: Value, b: Value) -> bool {
        if a.is_number() {
            return b.is_number() && a.as_num() == b.as_num();
        }
        if a == b {
            return true;
        }
        if let (Some(x), Some(y)) = (a.as_string(), b.as_string()) {
            return self.str_eq(x, y);
        }
        if let (Some(x), Some(y)) = (a.as_bigint(), b.as_bigint()) {
            return self.heap[x] == self.heap[y];
        }
        false
    }
    pub(crate) fn str_eq(&mut self, x: StrId, y: StrId) -> bool {
        if x == y {
            return true;
        }
        let (a, b) = (&self.heap[x], &self.heap[y]);
        if a.len() != b.len() {
            return false;
        }
        if let (Some(p), Some(q)) = (a.atom(), b.atom()) {
            return p == q;
        }
        self.heap.flatten(x);
        self.heap.flatten(y);
        self.heap[x].view() == self.heap[y].view()
    }
    pub fn same_value(&mut self, a: Value, b: Value) -> bool {
        if a.is_number() && b.is_number() {
            let (x, y) = (a.as_num(), b.as_num());
            return (x.is_nan() && y.is_nan()) || (x == y && x.is_sign_negative() == y.is_sign_negative());
        }
        self.strict_eq(a, b)
    }
    pub fn same_value_zero(&mut self, a: Value, b: Value) -> bool {
        (a.is_double() && b.is_double() && a.as_num().is_nan() && b.as_num().is_nan()) || self.strict_eq(a, b)
    }

    pub fn loose_eq(&mut self, a: Value, b: Value) -> JsResult<bool> {
        if a.is_nullish() || b.is_nullish() {
            return Ok(a.is_nullish() && b.is_nullish());
        }
        let class = |v: Value| match v {
            v if v.is_number() => 0,
            v if v.is_string() => 1,
            v if v.is_bigint() => 2,
            v if v.is_symbol() => 3,
            v if v.is_bool() => 4,
            _ => 5,
        };
        if class(a) == class(b) {
            return Ok(self.strict_eq(a, b));
        }
        if a.is_bool() {
            return self.loose_eq(Value::int(a.is_true() as i32), b);
        }
        if b.is_bool() {
            return self.loose_eq(a, Value::int(b.is_true() as i32));
        }
        if a.is_object() {
            let p = self.to_primitive(a, Hint::Default)?;
            return self.loose_eq(p, b);
        }
        if b.is_object() {
            let p = self.to_primitive(b, Hint::Default)?;
            return self.loose_eq(a, p);
        }
        if a.is_symbol() || b.is_symbol() {
            return Ok(false);
        }
        // Numbers, strings and BigInts of different types.
        match (a.as_bigint(), b.as_bigint()) {
            (Some(_), None) => self.bigint_eq(a, b),
            (None, Some(_)) => self.bigint_eq(b, a),
            _ => Ok(self.to_num(a)? == self.to_num(b)?),
        }
    }
    fn bigint_eq(&mut self, big: Value, other: Value) -> JsResult<bool> {
        let Some(x) = big.as_bigint() else { return Ok(false) };
        if let Some(s) = other.as_string() {
            let t = self.heap.str_to_rust(s);
            return Ok(BigInt::parse(&t).is_some_and(|b| b == self.heap[x]));
        }
        Ok(self.heap[x].cmp_f64(other.as_num()) == Some(Ordering::Equal))
    }

    /// Relational comparison; `None` if the operands are unordered (NaN).
    pub fn compare(&mut self, a: Value, b: Value) -> JsResult<Option<Ordering>> {
        if a.is_number() && b.is_number() {
            return Ok(a.as_num().partial_cmp(&b.as_num()));
        }
        let a = self.to_primitive(a, Hint::Number)?;
        let b = self.to_primitive(b, Hint::Number)?;
        if let (Some(x), Some(y)) = (a.as_string(), b.as_string()) {
            return Ok(Some(self.str_cmp(x, y)));
        }
        if a.is_bigint() || b.is_bigint() {
            let big = |vm: &mut Vm, v: Value| -> Option<BigInt> {
                if let Some(b) = v.as_bigint() {
                    return Some(vm.heap[b].clone());
                }
                let s = v.as_string()?;
                BigInt::parse(&vm.heap.str_to_rust(s))
            };
            if a.is_string() || b.is_string() || (a.is_bigint() && b.is_bigint()) {
                return Ok(match (big(self, a), big(self, b)) {
                    (Some(x), Some(y)) => Some(x.cmp(&y)),
                    _ => None,
                });
            }
            if let Some(x) = a.as_bigint() {
                let y = self.prim_to_num(b)?;
                return Ok(self.heap[x].cmp_f64(y));
            }
            if let Some(y) = b.as_bigint() {
                let x = self.prim_to_num(a)?;
                return Ok(self.heap[y].cmp_f64(x).map(Ordering::reverse));
            }
        }
        let (x, y) = (self.prim_to_num(a)?, self.prim_to_num(b)?);
        Ok(x.partial_cmp(&y))
    }
    pub(crate) fn str_cmp(&mut self, x: StrId, y: StrId) -> Ordering {
        if x == y {
            return Ordering::Equal;
        }
        self.heap.flatten(x);
        self.heap.flatten(y);
        self.heap[x].view().cmp(&self.heap[y].view())
    }

    /// Normalises a value so that `SameValueZero` becomes bit equality.
    pub(crate) fn map_key(&mut self, v: Value) -> Value {
        if v.is_double() {
            let d = v.as_num();
            return if d == 0.0 { Value::ZERO } else { Value::num(d) };
        }
        if let Some(s) = v.as_string() {
            return Value::string(self.heap.intern(s));
        }
        if let Some(b) = v.as_bigint() {
            return self.intern_bigint(b);
        }
        v
    }
    /// BigInts used as keys become private wrapper strings, which intern.
    fn intern_bigint(&mut self, b: BigId) -> Value {
        // The prefix cannot be produced by accident: it is a noncharacter.
        let mut buf = StrBuf::new();
        buf.push_unit(0xffff);
        buf.push_str(&self.heap[b].to_string_radix(16));
        let s = self.heap.str_from_buf(buf);
        Value::string(self.heap.intern(s))
    }
    /// Undoes the BigInt part of [`Self::map_key`] when keys are handed out.
    pub(crate) fn unmap_key(&mut self, v: Value) -> Value {
        if let Some(s) = v.as_string() {
            let view = self.heap[s].view();
            if view.get(0) == Some(0xffff) && view.len() > 1 {
                let digits = view.slice(1, view.len()).to_rust();
                if let Some(b) = BigInt::parse_radix(&digits, 16) {
                    return self.heap.new_bigint(b);
                }
            }
        }
        v
    }

    // ---- operators -----------------------------------------------------

    pub(crate) fn concat(&mut self, a: StrId, b: StrId) -> JsResult<Value> {
        match self.heap.concat(a, b) {
            Some(s) => Ok(Value::string(s)),
            None => self.range_error("Invalid string length"),
        }
    }

    pub(crate) fn add_slow(&mut self, a: Value, b: Value) -> JsResult<Value> {
        if let (Some(x), Some(y)) = (a.as_string(), b.as_string()) {
            return self.concat(x, y);
        }
        let a = self.to_primitive(a, Hint::Default)?;
        let b = self.to_primitive(b, Hint::Default)?;
        if a.is_string() || b.is_string() {
            let x = self.to_str(a)?;
            let y = self.to_str(b)?;
            return self.concat(x, y);
        }
        if let (Some(x), Some(y)) = (a.as_bigint(), b.as_bigint()) {
            let r = self.heap[x].add(&self.heap[y]);
            return Ok(self.heap.new_bigint(r));
        }
        if a.is_bigint() || b.is_bigint() {
            return self.mixed_bigint();
        }
        Ok(Value::num(self.prim_to_num(a)? + self.prim_to_num(b)?))
    }

    fn mixed_bigint<T>(&mut self) -> JsResult<T> {
        self.type_error("Cannot mix BigInt and other types, use explicit conversions")
    }

    pub(crate) fn arith_slow(&mut self, op: Arith, a: Value, b: Value) -> JsResult<Value> {
        let a = self.to_numeric(a)?;
        let b = self.to_numeric(b)?;
        if a.is_number() && b.is_number() {
            return Ok(number_op(op, a.as_num(), b.as_num()));
        }
        let (Some(x), Some(y)) = (a.as_bigint(), b.as_bigint()) else { return self.mixed_bigint() };
        let (x, y) = (&self.heap[x], &self.heap[y]);
        let r = match op {
            Arith::Sub => Some(x.sub(y)),
            Arith::Mul => Some(x.mul(y)),
            Arith::Div | Arith::Mod => match x.divrem(y) {
                Some((q, r)) => Some(if op == Arith::Div { q } else { r }),
                None => return self.range_error("Division by zero"),
            },
            Arith::Exp if y.is_negative() => return self.range_error("Exponent must be non-negative"),
            Arith::Exp => x.pow(y),
            Arith::BitAnd => Some(x.bitop(y, |a, b| a & b)),
            Arith::BitOr => Some(x.bitop(y, |a, b| a | b)),
            Arith::BitXor => Some(x.bitop(y, |a, b| a ^ b)),
            Arith::Shl => x.shl(y),
            Arith::Shr => x.shl(&y.neg()),
            Arith::UShr => return self.type_error("BigInts have no unsigned right shift, use >> instead"),
        };
        match r {
            Some(r) => Ok(self.heap.new_bigint(r)),
            None => self.range_error("Maximum BigInt size exceeded"),
        }
    }

    pub(crate) fn negate(&mut self, v: Value) -> JsResult<Value> {
        let v = self.to_numeric(v)?;
        if let Some(b) = v.as_bigint() {
            let r = self.heap[b].neg();
            return Ok(self.heap.new_bigint(r));
        }
        Ok(Value::num(-v.as_num()))
    }
    pub(crate) fn bit_not(&mut self, v: Value) -> JsResult<Value> {
        let v = self.to_numeric(v)?;
        if let Some(b) = v.as_bigint() {
            let r = self.heap[b].not();
            return Ok(self.heap.new_bigint(r));
        }
        Ok(Value::int(!numconv::to_int32(v.as_num())))
    }
    /// `++` / `--`.
    pub(crate) fn step(&mut self, v: Value, by: i32) -> JsResult<Value> {
        let v = self.to_numeric(v)?;
        if let Some(b) = v.as_bigint() {
            let r = self.heap[b].add(&BigInt::from_i64(by as i64));
            return Ok(self.heap.new_bigint(r));
        }
        Ok(Value::num(v.as_num() + by as f64))
    }

    pub fn instance_of(&mut self, v: Value, class: Value) -> JsResult<bool> {
        let Some(c) = class.as_object() else {
            let name = self.operand_name(class);
            return self.type_error(format!("Right-hand side of 'instanceof' is not an object: {name}"));
        };
        let has = self.get(class, sym::HAS_INSTANCE.into())?;
        if !has.is_nullish() && has != Value::object(self.realm.function_has_instance()) {
            let r = self.call(has, class, &[v])?;
            return Ok(self.truthy(r));
        }
        if !self.heap[c].is_callable() {
            return self.type_error("Right-hand side of 'instanceof' is not callable");
        }
        self.ordinary_instance_of(v, class)
    }
    pub(crate) fn ordinary_instance_of(&mut self, v: Value, class: Value) -> JsResult<bool> {
        let Some(c) = class.as_object() else { return Ok(false) };
        if let Kind::Bound(b) = &self.heap[c].kind {
            let target = b.target;
            if crate::stack::is_low() {
                return self.stack_overflow();
            }
            return self.instance_of(v, target);
        }
        let Some(mut o) = v.as_object() else { return Ok(false) };
        let proto = self.get(class, names::PROTOTYPE.into())?;
        let Some(proto) = proto.as_object() else {
            return self.type_error("Function has non-object prototype in instanceof check");
        };
        while let Some(p) = self.proto_of(o)? {
            if p == proto {
                return Ok(true);
            }
            o = p;
        }
        Ok(false)
    }

    pub(crate) fn has_in(&mut self, key: Value, obj: Value) -> JsResult<bool> {
        let Some(o) = obj.as_object() else {
            let k = self.brief(key);
            let v = self.brief(obj);
            return self.type_error(format!("Cannot use 'in' operator to search for {k} in {v}"));
        };
        let k = self.to_key(key)?;
        self.has_property(o, k)
    }

    /// Concatenates stack slots the way template literals do.
    pub(crate) fn concat_slots(&mut self, from: usize, count: usize) -> JsResult<Value> {
        for i in from..from + count {
            let v = self.stack_at(i);
            if !v.is_string() {
                let s = self.to_str(v)?;
                self.stack_set(i, Value::string(s));
            }
        }
        let part = |vm: &Vm, i: usize| vm.stack_at(i).as_string().unwrap_or(names::EMPTY);
        let total: usize = (from..from + count).map(|i| self.heap[part(self, i)].len()).sum();
        if total > 256 {
            // Long pieces: share them through a rope.
            let mut acc = part(self, from);
            for i in from + 1..from + count {
                let s = part(self, i);
                match self.concat(acc, s)?.as_string() {
                    Some(s) => acc = s,
                    None => break,
                }
            }
            return Ok(Value::string(acc));
        }
        let mut buf = StrBuf::with_capacity(total);
        for i in from..from + count {
            let s = part(self, i);
            buf.push_view(self.heap.view(s));
        }
        Ok(Value::string(self.heap.str_from_buf(buf)))
    }
}
