//! Renders values for the console, in the style of Node.js.

use super::*;
use crate::vm::promise::PromiseState;

const WIDTH: usize = 80;
const MAX_ITEMS: usize = 100;

struct Printer<'a> {
    vm: &'a mut Vm,
    depth: usize,
    max_depth: usize,
    open: Vec<ObjId>,
    /// Objects that contain themselves.
    circular: Vec<ObjId>,
    /// Depth of the object most recently expanded.
    last_depth: usize,
}

/// Describes a value. Never runs script.
pub fn inspect(vm: &mut Vm, v: Value) -> String {
    inspect_depth(vm, v, 2)
}

pub fn inspect_depth(vm: &mut Vm, v: Value, max_depth: usize) -> String {
    vm.without_gc(|vm| {
        Printer { vm, depth: 0, max_depth, open: Vec::new(), circular: Vec::new(), last_depth: 0 }.value(v)
    })
}

/// Text of a value as a top-level `console.log` argument: strings are bare.
pub fn display(vm: &mut Vm, v: Value) -> String {
    match v.as_string() {
        Some(s) => vm.heap.str_to_rust(s),
        None => inspect(vm, v),
    }
}

fn quoted(s: &str) -> String {
    let q = if !s.contains('\'') {
        '\''
    } else if !s.contains('"') {
        '"'
    } else if !s.contains('`') && !s.contains("${") {
        '`'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(q);
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\u{b}' => out.push_str("\\v"),
            '\\' => out.push_str("\\\\"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

fn is_identifier(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && c.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

impl Printer<'_> {
    fn text(&mut self, s: StrId) -> String {
        self.vm.heap.str_to_rust(s)
    }

    /// An own data property, without running getters.
    fn data(&mut self, o: ObjId, key: StrId) -> Option<Value> {
        self.vm.heap.get_own(o, key.into()).filter(|p| p.attrs & attr::ACCESSOR == 0).map(|p| p.value)
    }

    fn value(&mut self, v: Value) -> String {
        if let Some(s) = v.as_string() {
            let t = self.text(s);
            if !t.contains('\u{fffd}') {
                return quoted(&t);
            }
            // Lone surrogates do not survive the conversion.
            let units: Vec<u16> = self.vm.heap.view(s).units().collect();
            let parts = char::decode_utf16(units).map(|r| match r {
                Ok(c) => c.to_string(),
                Err(e) => format!("\u{10ffff}{:x}", e.unpaired_surrogate()),
            });
            let text = quoted(&parts.collect::<String>());
            let mut out = String::new();
            let mut rest = text.as_str();
            while let Some(i) = rest.find('\u{10ffff}') {
                out.push_str(&rest[..i]);
                out.push_str("\\u");
                out.push_str(&rest[i + 4..i + 8]);
                rest = &rest[i + 8..];
            }
            return out + rest;
        }
        if let Some(s) = v.as_symbol() {
            return self.vm.heap.key_to_string(s.into());
        }
        if v.is_double() && v.as_num() == 0.0 && v.as_num().is_sign_negative() {
            return "-0".into();
        }
        if v.is_bigint() {
            return self.vm.to_text(v).unwrap_or_default() + "n";
        }
        match v.as_object() {
            Some(o) => self.object(o),
            None if v.is_hole() => "<empty item>".into(),
            None => self.vm.to_text(v.or_undefined()).unwrap_or_default(),
        }
    }

    /// Name of the constructor found through the prototype chain.
    fn class_name(&mut self, o: ObjId) -> Option<String> {
        let mut cur = Some(o);
        while let Some(c) = cur {
            if let Some(f) = self.data(c, names::CONSTRUCTOR).and_then(|v| v.as_object()) {
                if let Some(n) = self.data(f, names::NAME).and_then(|v| v.as_string()) {
                    let n = self.text(n);
                    if !n.is_empty() {
                        return Some(n);
                    }
                }
            }
            cur = self.vm.heap.proto_of(c);
        }
        None
    }

    /// `Symbol.toStringTag` if it is a plain string.
    fn tag(&mut self, o: ObjId) -> Option<String> {
        let mut cur = Some(o);
        while let Some(c) = cur {
            if let Some(p) = self.vm.heap.get_own(c, names::sym::TO_STRING_TAG.into()) {
                return p.value.as_string().map(|s| self.text(s)).filter(|s| !s.is_empty());
            }
            cur = self.vm.heap.proto_of(c);
        }
        None
    }

    fn function(&mut self, o: ObjId) -> String {
        let name = self.data(o, names::NAME).and_then(|v| v.as_string()).map(|s| self.text(s)).unwrap_or_default();
        let mut kind = "Function";
        if let Kind::Closure(c) = &self.vm.heap[o].kind {
            if c.func.is_class_ctor() {
                let base = self.vm.heap.proto_of(o).filter(|&p| p != self.vm.realm.function_proto);
                let base = base.and_then(|b| self.data(b, names::NAME)).and_then(|v| v.as_string());
                let base = base.map(|b| format!(" extends {}", self.text(b))).unwrap_or_default();
                let name = if name.is_empty() { "(anonymous)".into() } else { name };
                return format!("[class {name}{base}]");
            }
            kind = match (c.func.is_async, c.func.is_generator) {
                (false, false) => "Function",
                (true, false) => "AsyncFunction",
                (false, true) => "GeneratorFunction",
                (true, true) => "AsyncGeneratorFunction",
            };
        }
        if name.is_empty() { format!("[{kind} (anonymous)]") } else { format!("[{kind}: {name}]") }
    }

    fn object(&mut self, o: ObjId) -> String {
        if self.open.contains(&o) {
            let n = self.circular.iter().position(|c| *c == o).unwrap_or_else(|| {
                self.circular.push(o);
                self.circular.len() - 1
            });
            return format!("[Circular *{}]", n + 1);
        }
        let class = self.class_name(o);
        let named = class.clone().unwrap_or_else(|| "[Object: null prototype]".into());
        let nested = self.depth > self.max_depth;
        self.open.push(o);
        self.depth += 1;
        let r = self.contents(o, class, named, nested);
        self.depth -= 1;
        self.open.pop();
        match self.circular.iter().position(|c| *c == o) {
            Some(n) => format!("<ref *{}> {r}", n + 1),
            None => r,
        }
    }

    fn contents(&mut self, o: ObjId, class: Option<String>, named: String, nested: bool) -> String {
        let last_depth = self.last_depth;
        if !nested {
            self.last_depth = self.depth;
        }
        let mut numeric = false;
        // Prefix shown before the braces, bracket style and leading entries.
        let mut items: Vec<String> = Vec::new();
        let mut prefix = String::new();
        let (mut open, mut close) = ("{", "}");
        let mut index_keys = false;
        let prefix_unless = |plain: &str| if named == plain { String::new() } else { format!("{named} ") };
        match &self.vm.heap[o].kind {
            Kind::Array(_) | Kind::SparseArray(_) => {
                let n = self.vm.heap.array_len(o).unwrap_or(0) as usize;
                if nested && n > 0 {
                    return format!("[{}]", class.unwrap_or("Array".into()));
                }
                (open, close) = ("[", "]");
                if named != "Array" {
                    prefix = format!("{named}({n}) ");
                }
                self.elements(o, n, &mut items);
                numeric = matches!(&self.vm.heap[o].kind, Kind::Array(v) if v.iter().take(MAX_ITEMS).all(|v| v.is_number() || v.is_bigint()));
                index_keys = true;
            }
            Kind::Arguments(v) => {
                let v = v.clone();
                (open, close) = ("[", "]");
                prefix = "[Arguments] ".into();
                items = v.into_iter().take(MAX_ITEMS).map(|v| self.value(v)).collect();
                index_keys = true;
            }
            Kind::TypedArray(t) => {
                let t = *t;
                let n = t.length as usize;
                if nested {
                    return format!("[{named}]");
                }
                (open, close) = ("[", "]");
                prefix = format!("{named}({n}) ");
                for i in 0..n.min(MAX_ITEMS) {
                    let v = self.vm.heap.typed_get(&t, i).unwrap_or(Value::UNDEFINED);
                    items.push(self.value(v));
                }
                if n > MAX_ITEMS {
                    items.push(more(n - MAX_ITEMS));
                }
                numeric = true;
                index_keys = true;
            }
            Kind::Map(m) => {
                let list: Vec<_> = m.iter().take(MAX_ITEMS).collect();
                let n = m.len();
                if nested {
                    return format!("[{named}]");
                }
                prefix = format!("{named}({n}) ");
                self.note_tag(o, &named, &mut prefix);
                for (k, v) in list {
                    let k = self.vm.unmap_key(k);
                    items.push(format!("{} => {}", self.value(k), self.value(v)));
                }
                if n > MAX_ITEMS {
                    items.push(more(n - MAX_ITEMS));
                }
            }
            Kind::Set(m) => {
                let list: Vec<_> = m.iter().take(MAX_ITEMS).collect();
                let n = m.len();
                if nested {
                    return format!("[{named}]");
                }
                prefix = format!("{named}({n}) ");
                self.note_tag(o, &named, &mut prefix);
                for (k, _) in list {
                    let k = self.vm.unmap_key(k);
                    items.push(self.value(k));
                }
                if n > MAX_ITEMS {
                    items.push(more(n - MAX_ITEMS));
                }
            }
            Kind::Closure(_) | Kind::Native(_) | Kind::NativeClosure(_) | Kind::HostFn(_) | Kind::Bound(_) => {
                prefix = self.function(o);
            }
            Kind::Error => {
                prefix = self.error(o);
            }
            Kind::RegExp(r) => {
                let (s, f) = (r.source, r.flags);
                prefix = format!("/{}/{}", self.text(s), f.text());
            }
            Kind::Date(t) => {
                let t = *t;
                prefix = if t.is_nan() { "Invalid Date".into() } else { date::iso_string(t) };
            }
            Kind::Primitive(p) => {
                let p = *p;
                prefix = format!("[{named}: {}]", self.value(p));
                if p.is_string() {
                    index_keys = true;
                }
            }
            Kind::Promise(_) => {
                prefix = prefix_unless("");
                match self.vm.promise_state(Value::object(o)) {
                    Some((PromiseState::Pending, _)) | None => items.push("<pending>".into()),
                    Some((PromiseState::Fulfilled, v)) => items.push(self.value(v)),
                    Some((PromiseState::Rejected, v)) => {
                        let t = self.value(v);
                        items.push(format!("<rejected> {t}"));
                    }
                }
            }
            Kind::Proxy(p) => {
                let t = p.target;
                self.depth -= 1;
                let r = if t.is_null() { "<Revoked Proxy>".into() } else { self.value(t) };
                self.depth += 1;
                return r;
            }
            Kind::ArrayBuffer(b) => {
                let n = b.len();
                let hex: Vec<String> = b.iter().take(50).map(|b| format!("{b:02x}")).collect();
                let rest = if n > 50 { format!(" ... {} more bytes", n - 50) } else { String::new() };
                prefix = prefix_unless("");
                items.push(format!("[Uint8Contents]: <{}{rest}>", hex.join(" ")));
                items.push(format!("byteLength: {n}"));
            }
            Kind::WeakMap(_) | Kind::WeakSet(_) | Kind::WeakRef(_) => {
                return format!("{named} {{ <items unknown> }}");
            }
            Kind::Coroutine(_) => prefix = "Object [Generator] ".into(),
            Kind::Namespace(_) => prefix = "[Module: null prototype] ".into(),
            Kind::Host(h) => {
                let name = self.vm.host_classes[h.class as usize].name;
                prefix = format!("{} ", class.unwrap_or(name.into()));
            }
            _ => {
                if nested && !self.vm.heap.own_keys(o).is_empty() {
                    return format!("[{}]", class.unwrap_or("Object: null prototype".into()));
                }
                prefix = prefix_unless("Object");
                if let Some(t) = self.tag(o).filter(|t| *t != named) {
                    prefix = format!("{named} [{t}] ");
                }
            }
        }
        let complete = !prefix.is_empty() && !prefix.ends_with(' ');
        let elements = items.len();
        self.properties(o, index_keys, complete, &mut items);
        if items.is_empty() {
            self.last_depth = last_depth;
        }
        if complete {
            if items.is_empty() {
                return prefix;
            }
            prefix.push(' ');
        }
        self.layout(&prefix, open, close, items, numeric && elements > 0)
    }

    /// Mentions the `Symbol.toStringTag` of an object if it says something else
    /// than the class name.
    fn note_tag(&mut self, o: ObjId, named: &str, prefix: &mut String) {
        if let Some(t) = self.tag(o).filter(|t| t != named) {
            prefix.push_str(&format!("[{t}] "));
        }
    }

    fn elements(&mut self, o: ObjId, n: usize, items: &mut Vec<String>) {
        let mut holes = 0;
        let flush = |holes: &mut usize, items: &mut Vec<String>| {
            if *holes > 0 {
                items.push(format!("<{holes} empty item{}>", if *holes > 1 { "s" } else { "" }));
                *holes = 0;
            }
        };
        let mut i = 0;
        while i < n && items.len() < MAX_ITEMS {
            match self.vm.heap.get_own(o, PropKey::Index(i as u32)) {
                Some(p) => {
                    flush(&mut holes, items);
                    items.push(self.property(p));
                }
                None => holes += 1,
            }
            i += 1;
            if holes > 1_000_000 {
                holes += n - i;
                i = n;
            }
        }
        flush(&mut holes, items);
        if i < n {
            items.push(more(n - i));
        }
    }

    fn properties(&mut self, o: ObjId, skip_indices: bool, is_special: bool, items: &mut Vec<String>) {
        for k in self.vm.heap.own_keys(o) {
            if skip_indices && matches!(k, PropKey::Index(_)) {
                continue;
            }
            let Some(p) = self.vm.heap.get_own(o, k) else { continue };
            if p.attrs & attr::E == 0 {
                continue;
            }
            if is_special && k == names::STACK.into() {
                continue;
            }
            let name = match k {
                PropKey::Name(n) if n.is_symbol() => format!("[{}]", self.vm.heap.key_to_string(k)),
                _ => {
                    let s = self.vm.heap.key_to_string(k);
                    if s == "__proto__" {
                        "['__proto__']".to_owned()
                    } else if is_identifier(&s) {
                        s
                    } else {
                        quoted(&s)
                    }
                }
            };
            items.push(format!("{name}: {}", self.property(p)));
        }
    }

    fn property(&mut self, p: OwnProp) -> String {
        if p.attrs & attr::ACCESSOR == 0 {
            return self.value(p.value);
        }
        let (get, set) = self.vm.accessor_parts(p.value);
        match (get.is_undefined(), set.is_undefined()) {
            (false, false) => "[Getter/Setter]".to_owned(),
            (false, true) => "[Getter]".to_owned(),
            _ => "[Setter]".to_owned(),
        }
    }

    fn error(&mut self, o: ObjId) -> String {
        let stack = self.data(o, names::STACK).and_then(|v| v.as_string()).map(|s| self.text(s));
        let text = stack.unwrap_or_else(|| {
            let msg = self.data(o, names::MESSAGE).and_then(|v| v.as_string());
            let msg = msg.map(|m| self.text(m)).unwrap_or_default();
            let class = self.class_name(o).unwrap_or("Error".into());
            if msg.is_empty() { format!("[{class}]") } else { format!("[{class}: {msg}]") }
        });
        let text = if self.depth > 1 { text.replace('\n', "\n    ") } else { text };
        let mut extra = Vec::new();
        for key in [names::CAUSE, names::ERRORS] {
            if let Some(v) = self.data(o, key) {
                let k = self.text(key);
                extra.push(format!("[{k}]: {}", self.value(v)));
            }
        }
        if extra.is_empty() { text } else { format!("{text} {{\n  {}\n}}", extra.join(",\n").replace('\n', "\n  ")) }
    }

    fn layout(&self, prefix: &str, open: &str, close: &str, items: Vec<String>, numeric: bool) -> String {
        if items.is_empty() {
            return format!("{prefix}{open}{close}");
        }
        let indent = (self.depth - 1) * 2;
        if open == "[" && items.len() > 6 {
            if let Some(rows) = columns(&items, indent, numeric) {
                return format!("{prefix}{open}\n  {}\n{close}", rows.join(",\n  "));
            }
        }
        let shallow = self.last_depth.saturating_sub(self.depth) < 3;
        let start = items.len() * 2 + indent + prefix.chars().count() + 11;
        let total = items.iter().map(|s| s.encode_utf16().count()).sum::<usize>() + start;
        if shallow && total <= WIDTH && !items.iter().any(|s| s.contains('\n')) && !prefix.contains('\n') {
            return format!("{prefix}{open} {} {close}", items.join(", "));
        }
        let body: Vec<String> = items.iter().map(|s| s.replace('\n', "\n  ")).collect();
        format!("{prefix}{open}\n  {}\n{close}", body.join(",\n  "))
    }
}

fn more(n: usize) -> String {
    format!("... {n} more item{}", if n > 1 { "s" } else { "" })
}

/// Arranges many short array elements in aligned columns.
fn columns(items: &[String], indent: usize, numeric: bool) -> Option<Vec<String>> {
    let (list, rest) =
        if items.len() > MAX_ITEMS { items.split_at(items.len() - 1) } else { (items, &items[items.len()..]) };
    let widths: Vec<usize> = list.iter().map(|s| s.chars().count()).collect();
    let longest = widths.iter().max()?;
    let max = longest + 2;
    let total: usize = widths.iter().map(|w| w + 2).sum();
    if max * 3 + indent >= WIDTH || (total as f64 / max as f64 <= 5.0 && *longest > 6) {
        return None;
    }
    let bias = (max as f64 - 3.0 - (max as f64 - total as f64 / items.len() as f64).sqrt()).max(1.0);
    let square = ((2.5 * bias * list.len() as f64).sqrt() / bias).round() as usize;
    let cols = square.min((WIDTH - indent) / max).min(12);
    if cols <= 1 {
        return None;
    }
    let col_widths: Vec<usize> =
        (0..cols).map(|c| widths.iter().skip(c).step_by(cols).max().copied().unwrap_or(0)).collect();
    let numeric = numeric && !list.iter().any(|s| s.contains(": "));
    let mut rows = Vec::new();
    for (r, row) in list.chunks(cols).enumerate() {
        let mut out = String::new();
        for (c, s) in row.iter().enumerate() {
            let last = c + 1 == row.len();
            let pad = " ".repeat(col_widths[c] - widths[r * cols + c]);
            if numeric {
                out.push_str(&pad);
            }
            out.push_str(s);
            if !last {
                out.push_str(", ");
                if !numeric {
                    out.push_str(&pad);
                }
            }
        }
        rows.push(out);
    }
    rows.extend(rest.iter().cloned());
    Some(rows)
}
