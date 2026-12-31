//! Values that go back and forth between the application and scripts.

use tb_js::object::ElemType;
use tb_js::{JsResult, Kind, PropKey, Value as Js, Vm};

/// A value of a script, detached from it. Can be sent to other threads.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    /// `null` and `undefined`.
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    /// `ArrayBuffer` and `Uint8Array`.
    Bytes(Vec<u8>),
    /// `Float64Array`, the quickest way to hand over a column of numbers.
    Floats(Vec<f64>),
    /// `Float32Array`.
    Singles(Vec<f32>),
    /// `Int32Array`.
    Ints(Vec<i32>),
    List(Vec<Value>),
    /// A plain object with its properties in order.
    Map(Vec<(String, Value)>),
}

/// Deeper values are cut off; they usually contain themselves.
const MAX_DEPTH: u32 = 200;

impl Value {
    /// The property of an object.
    pub fn get(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Map(m) => m.iter().find(|p| p.0 == name).map(|p| &p.1),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }

    /// The value as JSON. Arrays of numbers become lists, and numbers that JSON does not
    /// know become `null`.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out);
        out
    }

    fn write_json(&self, out: &mut String) {
        fn number(v: f64, out: &mut String) {
            if v.is_finite() {
                out.push_str(&tb_js::numconv::number_to_string(v));
            } else {
                out.push_str("null");
            }
        }
        fn list<T: Copy>(l: &[T], out: &mut String, write: impl Fn(T, &mut String)) {
            out.push('[');
            for (i, v) in l.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(*v, out);
            }
            out.push(']');
        }
        match self {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => number(*n, out),
            Value::Text(s) => write_text(s, out),
            Value::Bytes(b) => list(b, out, |v, o| number(v as f64, o)),
            Value::Floats(b) => list(b, out, number),
            Value::Singles(b) => list(b, out, |v, o| number(v as f64, o)),
            Value::Ints(b) => list(b, out, |v, o| number(v as f64, o)),
            Value::List(l) => {
                out.push('[');
                for (i, v) in l.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write_json(out);
                }
                out.push(']');
            }
            Value::Map(m) => {
                out.push('{');
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_text(k, out);
                    out.push(':');
                    v.write_json(out);
                }
                out.push('}');
            }
        }
    }

    /// Reads JSON.
    pub fn from_json(text: &str) -> Result<Value, String> {
        let mut r = Reader { text, at: 0 };
        let v = r.value(0)?;
        r.space();
        if r.at < text.len() { Err(r.error("the end")) } else { Ok(v) }
    }

    /// Makes a value for a script.
    pub(crate) fn to_js(&self, vm: &mut Vm) -> Js {
        match self {
            Value::Null => Js::NULL,
            Value::Bool(b) => Js::bool(*b),
            Value::Number(n) => Js::num(*n),
            Value::Text(s) => vm.str(s),
            Value::Bytes(b) => vm.new_typed_array(ElemType::U8, b.clone()),
            Value::Floats(l) => vm.new_typed_array(ElemType::F64, l.iter().flat_map(|v| v.to_le_bytes()).collect()),
            Value::Singles(l) => vm.new_typed_array(ElemType::F32, l.iter().flat_map(|v| v.to_le_bytes()).collect()),
            Value::Ints(l) => vm.new_typed_array(ElemType::I32, l.iter().flat_map(|v| v.to_le_bytes()).collect()),
            Value::List(l) => {
                let l = l.iter().map(|v| v.to_js(vm)).collect();
                vm.new_array(l)
            }
            Value::Map(m) => {
                let o = vm.new_object();
                for (k, v) in m {
                    let v = v.to_js(vm);
                    let key = vm.heap.key(k);
                    vm.heap.define(o, key, v, tb_js::attr::ALL);
                }
                Js::object(o)
            }
        }
    }

    /// Takes a value from a script. Functions, symbols and what is nested too deeply become
    /// [`Value::Null`].
    pub(crate) fn from_js(vm: &mut Vm, v: Js) -> JsResult<Value> {
        Value::take(vm, v, 0)
    }

    fn take(vm: &mut Vm, v: Js, depth: u32) -> JsResult<Value> {
        if v.is_nullish() || v.is_symbol() || depth > MAX_DEPTH {
            return Ok(Value::Null);
        }
        if v.is_bool() {
            return Ok(Value::Bool(v.is_true()));
        }
        if v.is_number() {
            return Ok(Value::Number(v.as_num()));
        }
        let Some(o) = v.as_object() else { return Ok(Value::Text(vm.to_text(v)?)) };
        if let Some(bytes) = vm.buffer_source(v) {
            let bytes = bytes.to_vec();
            fn all<T, const N: usize>(b: &[u8], read: fn([u8; N]) -> T) -> Vec<T> {
                b.as_chunks::<N>().0.iter().map(|c| read(*c)).collect()
            }
            return Ok(match vm.typed_array_type(v) {
                Some(ElemType::F64) => Value::Floats(all(&bytes, f64::from_le_bytes)),
                Some(ElemType::F32) => Value::Singles(all(&bytes, f32::from_le_bytes)),
                Some(ElemType::I32) => Value::Ints(all(&bytes, i32::from_le_bytes)),
                None | Some(ElemType::U8 | ElemType::U8Clamped) => Value::Bytes(bytes),
                Some(_) => {
                    let n = vm.get_str(v, "length")?.as_num() as usize;
                    let mut l = Vec::with_capacity(n);
                    for i in 0..n {
                        let v = vm.get(v, PropKey::Index(i as u32))?;
                        l.push(Value::take(vm, v, depth + 1)?);
                    }
                    Value::List(l)
                }
            });
        }
        if vm.is_callable(v) {
            return Ok(Value::Null);
        }
        match &vm.heap[o].kind {
            Kind::Array(_) => {
                let n = vm.heap.array_len(o).unwrap_or(0);
                let mut l = Vec::with_capacity(n as usize);
                for i in 0..n {
                    let v = vm.get(v, PropKey::Index(i))?;
                    l.push(Value::take(vm, v, depth + 1)?);
                }
                Ok(Value::List(l))
            }
            Kind::Date(_) => {
                let text = vm.invoke(v, "toJSON", &[])?;
                Value::take(vm, text, depth + 1)
            }
            _ => {
                let mut m = Vec::new();
                for k in vm.enumerable_keys(o)? {
                    let v = vm.get(v, k)?;
                    let name = vm.heap.key_to_string(k);
                    m.push((name, Value::take(vm, v, depth + 1)?));
                }
                Ok(Value::Map(m))
            }
        }
    }
}

fn write_text(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn error(&self, what: &str) -> String {
        format!("expected {what} at position {} of the JSON text", self.at)
    }
    fn space(&mut self) {
        let rest = self.text.as_bytes()[self.at..].iter();
        self.at += rest.take_while(|b| matches!(b, b' ' | b'\n' | b'\r' | b'\t')).count();
    }
    fn next(&mut self) -> Option<u8> {
        self.space();
        self.text.as_bytes().get(self.at).copied()
    }
    fn eat(&mut self, b: u8) -> bool {
        let there = self.next() == Some(b);
        self.at += there as usize;
        there
    }

    fn value(&mut self, depth: u32) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err("the JSON text is nested too deeply".into());
        }
        match self.next() {
            Some(b'"') => Ok(Value::Text(self.string()?)),
            Some(b'[') => {
                self.at += 1;
                let mut l = Vec::new();
                while !self.eat(b']') {
                    if !l.is_empty() && !self.eat(b',') {
                        return Err(self.error("\",\" or \"]\""));
                    }
                    l.push(self.value(depth + 1)?);
                }
                Ok(Value::List(l))
            }
            Some(b'{') => {
                self.at += 1;
                let mut m = Vec::new();
                while !self.eat(b'}') {
                    if !m.is_empty() && !self.eat(b',') {
                        return Err(self.error("\",\" or \"}\""));
                    }
                    if self.next() != Some(b'"') {
                        return Err(self.error("a name"));
                    }
                    let name = self.string()?;
                    if !self.eat(b':') {
                        return Err(self.error("\":\""));
                    }
                    m.push((name, self.value(depth + 1)?));
                }
                Ok(Value::Map(m))
            }
            _ => {
                let rest = &self.text[self.at..];
                for (word, v) in [("null", Value::Null), ("true", Value::Bool(true)), ("false", Value::Bool(false))] {
                    if rest.starts_with(word) {
                        self.at += word.len();
                        return Ok(v);
                    }
                }
                let part = |b: &u8| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E');
                let len = rest.bytes().take_while(|b| part(b)).count();
                let v = rest[..len].parse().map_err(|_| self.error("a value"))?;
                self.at += len;
                Ok(Value::Number(v))
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let rest = &self.text[self.at..];
            let Some(i) = rest.find(['"', '\\']) else { return Err(self.error("the end of a text")) };
            out.push_str(&rest[..i]);
            self.at += i + 1;
            if rest.as_bytes()[i] == b'"' {
                return Ok(out);
            }
            let c = rest.as_bytes().get(i + 1).copied().unwrap_or(0);
            self.at += 1;
            out.push(match c {
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'"' | b'\\' | b'/' => c as char,
                b'u' => {
                    let mut unit = self.unit()?;
                    if (0xd800..0xdc00).contains(&unit) && self.text[self.at..].starts_with("\\u") {
                        self.at += 2;
                        let low = self.unit()?;
                        unit = 0x10000 + ((unit - 0xd800) << 10) + low.wrapping_sub(0xdc00) % 0x400;
                    }
                    char::from_u32(unit).unwrap_or('\u{fffd}')
                }
                _ => return Err(self.error("an escaped character")),
            });
        }
    }

    fn unit(&mut self) -> Result<u32, String> {
        let digits = self.text.get(self.at..self.at + 4).and_then(|d| u32::from_str_radix(d, 16).ok());
        let v = digits.ok_or_else(|| self.error("four digits"))?;
        self.at += 4;
        Ok(v)
    }
}

macro_rules! from {
    ($($t:ty, $v:ident => $e:expr;)*) => {
        $(impl From<$t> for Value {
            fn from($v: $t) -> Value {
                $e
            }
        })*
    };
}
from! {
    bool, v => Value::Bool(v);
    f64, v => Value::Number(v);
    f32, v => Value::Number(v as f64);
    i32, v => Value::Number(v as f64);
    u32, v => Value::Number(v as f64);
    &str, v => Value::Text(v.into());
    String, v => Value::Text(v);
    Vec<u8>, v => Value::Bytes(v);
    Vec<f64>, v => Value::Floats(v);
    Vec<f32>, v => Value::Singles(v);
    Vec<i32>, v => Value::Ints(v);
    Vec<Value>, v => Value::List(v);
    Vec<(String, Value)>, v => Value::Map(v);
    (), _v => Value::Null;
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Value {
        v.map_or(Value::Null, Into::into)
    }
}
