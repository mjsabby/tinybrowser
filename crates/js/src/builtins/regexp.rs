//! `RegExp`.

use super::*;
use crate::names::sym;
use crate::regexp::{self, Flags, Program, UNSET};
use crate::string::MAX_LEN;
use std::rc::Rc;

pub(super) fn init(vm: &mut Vm) {
    let p = vm.realm.regexp_proto;
    let c = vm.constructor("RegExp", 2, construct, p);
    vm.methods(
        c,
        &[("escape", 1, |vm, a| {
            let v = a.get(vm, 0);
            let Some(s) = v.as_string() else { return vm.type_error("RegExp.escape requires a string") };
            let t = escape(vm.heap.view(s));
            Ok(Value::string(vm.heap.str_from_buf(t)))
        })],
    );
    vm.methods(
        p,
        &[
            ("exec", 1, |vm, a| {
                let o = this_regexp(vm, a)?;
                let s = a.get(vm, 0);
                let s = vm.to_str(s)?;
                builtin_exec(vm, o, s)
            }),
            ("test", 1, |vm, a| {
                let (r, s) = (a.this(vm), a.get(vm, 0));
                let s = vm.to_str(s)?;
                if let Some(o) = pristine(vm, r) {
                    return Ok(Value::bool(match_at_last_index(vm, o, s)?));
                }
                Ok(Value::bool(!exec(vm, r, s)?.is_null()))
            }),
            ("toString", 0, |vm, a| {
                let r = a.this(vm);
                if !r.is_object() {
                    return vm.type_error("RegExp.prototype.toString requires that 'this' be an object");
                }
                let s = vm.get(r, names::SOURCE.into())?;
                let s = vm.to_text(s)?;
                let f = vm.get(r, names::FLAGS.into())?;
                let f = vm.to_text(f)?;
                Ok(vm.str(&format!("/{s}/{f}")))
            }),
        ],
    );
    let exec = vm.heap.key("exec");
    vm.realm.regexp_exec = vm.heap.get_own(p, exec).and_then(|p| p.value.as_object()).unwrap_or(p);
    symbol_method(vm, p, sym::MATCH, "[Symbol.match]", 1, symbol_match);
    symbol_method(vm, p, sym::MATCH_ALL, "[Symbol.matchAll]", 1, symbol_match_all);
    symbol_method(vm, p, sym::REPLACE, "[Symbol.replace]", 2, symbol_replace);
    symbol_method(vm, p, sym::SEARCH, "[Symbol.search]", 1, symbol_search);
    symbol_method(vm, p, sym::SPLIT, "[Symbol.split]", 2, symbol_split);

    vm.accessor(
        p,
        "source",
        |vm, a| {
            let this = a.this(vm);
            if this == Value::object(vm.realm.regexp_proto) {
                return Ok(vm.str("(?:)"));
            }
            let o = this_regexp(vm, a)?;
            let source = match &vm.heap[o].kind {
                Kind::RegExp(r) => r.source,
                _ => names::EMPTY,
            };
            let text = printable_source(vm.heap.view(source));
            Ok(match text {
                Some(t) => Value::string(vm.heap.str_from_buf(t)),
                None => Value::string(source),
            })
        },
        None,
        attr::C,
    );
    vm.accessor(
        p,
        "flags",
        |vm, a| {
            let r = a.this(vm);
            if let Some(f) = pristine(vm, r).and_then(|o| flags_of(vm, o)) {
                return Ok(vm.str(&f.text()));
            }
            if !r.is_object() {
                return vm.type_error("RegExp.prototype.flags getter called on non-object");
            }
            let mut out = String::new();
            for (name, c) in FLAG_NAMES {
                let v = vm.get_str(r, name)?;
                if vm.truthy(v) {
                    out.push(c);
                }
            }
            Ok(vm.str(&out))
        },
        None,
        attr::C,
    );
    macro_rules! flags {
        ($($name:literal => $field:ident),*) => {$(
            vm.accessor(p, $name, |vm, a| {
                if a.this(vm) == Value::object(vm.realm.regexp_proto) {
                    return Ok(Value::UNDEFINED);
                }
                let o = this_regexp(vm, a)?;
                Ok(Value::bool(flags_of(vm, o).is_some_and(|f| f.$field)))
            }, None, attr::C);
        )*};
    }
    flags!("hasIndices" => has_indices, "global" => global, "ignoreCase" => ignore_case, "multiline" => multiline,
        "dotAll" => dot_all, "unicode" => unicode, "unicodeSets" => unicode_sets, "sticky" => sticky);
}

const FLAG_NAMES: [(&str, char); 8] = [
    ("hasIndices", 'd'),
    ("global", 'g'),
    ("ignoreCase", 'i'),
    ("multiline", 'm'),
    ("dotAll", 's'),
    ("unicode", 'u'),
    ("unicodeSets", 'v'),
    ("sticky", 'y'),
];

/// Source text safe to put between slashes; `None` if it already is.
fn printable_source(v: StrView<'_>) -> Option<StrBuf> {
    if v.is_empty() {
        let mut b = StrBuf::new();
        b.push_str("(?:)");
        return Some(b);
    }
    let (mut in_class, mut escaped, mut changed) = (false, false, false);
    let mut out = StrBuf::with_capacity(v.len());
    for u in v.units() {
        let c = char::from_u32(u as u32).unwrap_or(' ');
        let text = match c {
            '\n' => Some("\\n"),
            '\r' => Some("\\r"),
            '\u{2028}' => Some("\\u2028"),
            '\u{2029}' => Some("\\u2029"),
            '/' if !in_class && !escaped => Some("\\/"),
            _ => None,
        };
        match text {
            Some(t) => {
                changed = true;
                out.push_str(if escaped { &t[1..] } else { t });
            }
            None => out.push_unit(u),
        }
        if escaped {
            escaped = false;
        } else {
            match c {
                '\\' => escaped = true,
                '[' => in_class = true,
                ']' => in_class = false,
                _ => {}
            }
        }
    }
    changed.then_some(out)
}

fn escape(v: StrView<'_>) -> StrBuf {
    let mut out = StrBuf::with_capacity(v.len() + 8);
    for (i, cp) in v.code_points().enumerate() {
        let c = char::from_u32(cp).unwrap_or('\u{fffd}');
        let control = match c {
            '\t' => Some('t'),
            '\n' => Some('n'),
            '\u{b}' => Some('v'),
            '\u{c}' => Some('f'),
            '\r' => Some('r'),
            _ => None,
        };
        if let Some(e) = control {
            out.push_unit(b'\\' as u16);
            out.push_unit(e as u16);
        } else if "^$\\.*+?()[]{}|/".contains(c) {
            out.push_unit(b'\\' as u16);
            out.push_unit(c as u16);
        } else if (i == 0 && c.is_ascii_alphanumeric()) || ",-=<>#&!%:;@~'`\"".contains(c) || c == ' ' {
            out.push_str(&format!("\\x{:02x}", cp));
        } else if (cp < 0x10000 && crate::string::is_space(cp as u16)) || (0xd800..0xe000).contains(&cp) {
            if cp < 0x100 {
                out.push_str(&format!("\\x{cp:02x}"));
            } else {
                out.push_str(&format!("\\u{cp:04x}"));
            }
        } else {
            out.push_code_point(cp);
        }
    }
    out
}

fn construct(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (pattern, flags) = (a.get(vm, 0), a.get(vm, 1));
    let is_rx = super::string::is_regexp(vm, pattern)?;
    if is_rx && !a.is_construct() && flags.is_undefined() {
        let c = vm.get(pattern, names::CONSTRUCTOR.into())?;
        if c == a.callee(vm) {
            return Ok(pattern);
        }
    }
    let inner = match pattern.as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::RegExp(r)) => Some((r.source, r.flags)),
        _ => None,
    };
    let (source, default_flags) = match inner {
        Some((s, f)) => (Value::string(s), vm.str(&f.text())),
        None if is_rx => (vm.get(pattern, names::SOURCE.into())?, vm.get(pattern, names::FLAGS.into())?),
        None => (pattern, Value::string(names::EMPTY)),
    };
    let flags = if flags.is_undefined() { default_flags } else { flags };
    let source = if source.is_undefined() { names::EMPTY } else { vm.to_str(source)? };
    let flags = vm.to_str(flags)?;
    let p = vm.realm.regexp_proto;
    let p = if a.is_construct() { vm.proto_from(a.new_target(), p)? } else { p };
    let (f, program) = vm.compile_regexp(source, flags)?;
    Ok(vm.new_regexp(p, source, f, program))
}

fn this_regexp(vm: &mut Vm, a: Args) -> JsResult<ObjId> {
    let v = a.this(vm);
    match v.as_object().filter(|&o| matches!(vm.heap[o].kind, Kind::RegExp(_))) {
        Some(o) => Ok(o),
        None => {
            let t = vm.brief(v);
            vm.type_error(format!("Receiver {t} is not a RegExp"))
        }
    }
}

fn flags_of(vm: &Vm, o: ObjId) -> Option<Flags> {
    match &vm.heap[o].kind {
        Kind::RegExp(r) => Some(r.flags),
        _ => None,
    }
}

impl Vm {
    pub(crate) fn compile_regexp(&mut self, source: StrId, flags: StrId) -> JsResult<(Flags, Rc<Program>)> {
        let Some(f) = Flags::parse(self.heap.view(flags)) else {
            let t = self.heap.str_to_rust(flags);
            let msg = format!("Invalid flags supplied to RegExp constructor '{t}'");
            return Err(self.throw(ErrorType::Syntax, &msg));
        };
        let text = self.heap.view(source);
        // Building the same expression again and again is a common pattern.
        if let Some(e) = self.regex_cache.iter().find(|e| e.1 == f && StrView::Wide(&e.0) == text) {
            return Ok((f, e.2.clone()));
        }
        match regexp::compile(text, f) {
            Ok(p) => {
                let p = Rc::new(p);
                let units = text.units().collect();
                if self.regex_cache.len() >= 32 {
                    self.regex_cache.remove(0);
                }
                self.regex_cache.push((units, f, p.clone()));
                Ok((f, p))
            }
            Err(e) => {
                let t = self.heap.str_to_rust(source);
                let msg = format!("Invalid regular expression: /{t}/{}: {e}", f.text());
                Err(self.throw(ErrorType::Syntax, &msg))
            }
        }
    }

    pub(crate) fn new_regexp(&mut self, proto: ObjId, source: StrId, flags: Flags, program: Rc<Program>) -> Value {
        let data = RegExpData { source, flags, program };
        let o = self.heap.new_object(Some(proto), Kind::RegExp(Box::new(data)));
        self.heap.define(o, names::LAST_INDEX.into(), Value::ZERO, attr::W);
        Value::object(o)
    }
}

/// A regular expression nobody has tampered with, which can be driven directly.
fn pristine(vm: &mut Vm, v: Value) -> Option<ObjId> {
    let o = v.as_object()?;
    if !matches!(vm.heap[o].kind, Kind::RegExp(_)) {
        return None;
    }
    let shape = &vm.heap[vm.heap[o].shape];
    if shape.proto != Some(vm.realm.regexp_proto) || shape.props.len() != 1 {
        return None;
    }
    if vm.regexp_epoch != vm.heap.proto_epoch {
        let p = vm.realm.regexp_proto;
        let key = vm.heap.key("exec");
        let exec = vm.heap.get_own(p, key).map(|p| p.value);
        if exec != Some(Value::object(vm.realm.regexp_exec)) {
            return None;
        }
        vm.regexp_epoch = vm.heap.proto_epoch;
    }
    Some(o)
}

/// Runs the matcher; on success the captures are in `vm.scratch`.
fn run(vm: &mut Vm, o: ObjId, s: StrId, start: usize, sticky: bool) -> JsResult<bool> {
    let Kind::RegExp(r) = &vm.heap[o].kind else { return Ok(false) };
    let program = r.program.clone();
    vm.heap.flatten(s);
    let r = program.exec(vm.heap[s].view(), start, sticky, &mut vm.scratch);
    match r {
        Ok(hit) => Ok(hit),
        Err(_) => vm.range_error("Regular expression too complex: too much backtracking"),
    }
}

fn last_index(vm: &mut Vm, o: ObjId) -> JsResult<f64> {
    let v = vm.heap.slot(o, 0);
    vm.to_length(v)
}
fn set_last_index(vm: &mut Vm, o: ObjId, i: usize) -> JsResult<()> {
    vm.set(Value::object(o), names::LAST_INDEX.into(), Value::index(i))
}

/// One match, honouring and updating `lastIndex`.
fn match_at_last_index(vm: &mut Vm, o: ObjId, s: StrId) -> JsResult<bool> {
    let Some(f) = flags_of(vm, o) else { return Ok(false) };
    let stateful = f.global || f.sticky;
    let start = last_index(vm, o)?;
    let start = if stateful { start } else { 0.0 };
    if start > vm.heap[s].len() as f64 {
        set_last_index(vm, o, 0)?;
        return Ok(false);
    }
    let mut start = start as usize;
    if f.full_unicode() && start > 0 {
        // Not in the middle of a surrogate pair.
        let v = vm.heap.view(s);
        let low = v.get(start).is_some_and(|u| (0xdc00..0xe000).contains(&u));
        if low && v.code_point_at(start - 1).1 == 2 {
            start -= 1;
        }
    }
    let hit = run(vm, o, s, start, f.sticky)?;
    if stateful {
        let end = if hit { vm.scratch.captures()[1] as usize } else { 0 };
        set_last_index(vm, o, end)?;
    }
    Ok(hit)
}

fn group_value(vm: &mut Vm, s: StrId, a: u32, b: u32) -> Value {
    if a == UNSET { Value::UNDEFINED } else { Value::string(vm.heap.substr(s, a as usize, b as usize)) }
}

/// Object holding the named groups, or undefined if the pattern has none.
fn named_groups(vm: &mut Vm, o: ObjId, value: &mut dyn FnMut(&mut Vm, usize) -> Value) -> Value {
    let Kind::RegExp(r) = &vm.heap[o].kind else { return Value::UNDEFINED };
    let program = r.program.clone();
    if program.names.is_empty() {
        return Value::UNDEFINED;
    }
    let g = vm.heap.new_object(None, Kind::Ordinary);
    for (name, list) in &program.names {
        // Duplicate names: the alternative that took part wins.
        let v = list.iter().map(|&i| value(vm, i as usize)).find(|v| !v.is_undefined());
        let key = vm.heap.key(name);
        vm.heap.define(g, key, v.unwrap_or(Value::UNDEFINED), attr::ALL);
    }
    Value::object(g)
}

/// The match array for the captures currently in `vm.scratch`.
fn match_result(vm: &mut Vm, o: ObjId, s: StrId) -> Value {
    let caps = vm.scratch.captures().to_vec();
    let groups: Vec<Value> = caps.chunks(2).map(|c| group_value(vm, s, c[0], c[1])).collect();
    let named = named_groups(vm, o, &mut |_, i| groups[i]);
    let r = vm.new_array(groups);
    let Some(id) = r.as_object() else { return r };
    vm.heap.define(id, names::INDEX.into(), Value::uint(caps[0]), attr::ALL);
    vm.heap.define(id, names::INPUT.into(), Value::string(s), attr::ALL);
    vm.heap.define(id, names::GROUPS.into(), named, attr::ALL);
    if flags_of(vm, o).is_some_and(|f| f.has_indices) {
        let mut pairs = Vec::new();
        for c in caps.chunks(2) {
            pairs.push(if c[0] == UNSET {
                Value::UNDEFINED
            } else {
                vm.new_array(vec![Value::uint(c[0]), Value::uint(c[1])])
            });
        }
        let named = named_groups(vm, o, &mut |_, i| pairs[i]);
        let ind = vm.new_array(pairs);
        if let Some(i) = ind.as_object() {
            vm.heap.define(i, names::GROUPS.into(), named, attr::ALL);
        }
        vm.heap.define(id, names::INDICES.into(), ind, attr::ALL);
    }
    r
}

fn builtin_exec(vm: &mut Vm, o: ObjId, s: StrId) -> JsResult<Value> {
    if match_at_last_index(vm, o, s)? { Ok(match_result(vm, o, s)) } else { Ok(Value::NULL) }
}

/// The specification's `RegExpExec`, which respects an overridden `exec`.
fn exec(vm: &mut Vm, r: Value, s: StrId) -> JsResult<Value> {
    let key = vm.heap.key("exec");
    let f = vm.get(r, key)?;
    if vm.is_callable(f) && f != Value::object(vm.realm.regexp_exec) {
        let v = vm.call(f, r, &[Value::string(s)])?;
        if !v.is_object() && !v.is_null() {
            return vm.type_error("exec result must be an object or null");
        }
        return Ok(v);
    }
    match r.as_object().filter(|&o| matches!(vm.heap[o].kind, Kind::RegExp(_))) {
        Some(o) => builtin_exec(vm, o, s),
        None => vm.type_error("not a regular expression"),
    }
}

/// Index after an empty match at `i`.
fn advance(vm: &mut Vm, s: StrId, i: usize, unicode: bool) -> usize {
    let v = vm.heap.view(s);
    if unicode && i < v.len() { i + v.code_point_at(i).1 } else { i + 1 }
}

fn string_arg(vm: &mut Vm, a: Args) -> JsResult<(Value, StrId)> {
    let r = a.this(vm);
    if !r.is_object() {
        return vm.type_error("RegExp method called on non-object");
    }
    let s = a.get(vm, 0);
    let s = vm.to_str(s)?;
    vm.protect(Value::string(s));
    Ok((r, s))
}

fn flag_text(vm: &mut Vm, r: Value) -> JsResult<String> {
    let f = vm.get(r, names::FLAGS.into())?;
    vm.to_text(f)
}

/// Calls `f` for each match of a global expression, driving the matcher directly.
fn each_match(
    vm: &mut Vm,
    o: ObjId,
    s: StrId,
    f: &mut dyn FnMut(&mut Vm, &[u32]) -> JsResult<()>,
) -> JsResult<()> {
    let Some(flags) = flags_of(vm, o) else { return Ok(()) };
    let mut at = 0;
    let len = vm.heap[s].len();
    while at <= len && run(vm, o, s, at, flags.sticky)? {
        let caps = vm.scratch.captures().to_vec();
        let end = caps[1] as usize;
        at = if caps[0] == caps[1] { advance(vm, s, end, flags.full_unicode()) } else { end };
        f(vm, &caps)?;
    }
    set_last_index(vm, o, 0)
}

fn symbol_match(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (r, s) = string_arg(vm, a)?;
    let flags = flag_text(vm, r)?;
    if !flags.contains('g') {
        return exec(vm, r, s);
    }
    let mut out = Vec::new();
    if let Some(o) = pristine(vm, r) {
        each_match(vm, o, s, &mut |vm, c| {
            out.push(Value::string(vm.heap.substr(s, c[0] as usize, c[1] as usize)));
            Ok(())
        })?;
    } else {
        let unicode = flags.contains(['u', 'v']);
        vm.set(r, names::LAST_INDEX.into(), Value::ZERO)?;
        loop {
            let m = exec(vm, r, s)?;
            if m.is_null() {
                break;
            }
            let t = vm.get(m, PropKey::Index(0))?;
            let t = vm.to_str(t)?;
            out.push(Value::string(t));
            if vm.heap[t].len() == 0 {
                bump_last_index(vm, r, s, unicode)?;
            }
        }
    }
    Ok(if out.is_empty() { Value::NULL } else { vm.new_array(out) })
}

fn bump_last_index(vm: &mut Vm, r: Value, s: StrId, unicode: bool) -> JsResult<()> {
    let i = vm.get(r, names::LAST_INDEX.into())?;
    let i = vm.to_length(i)?;
    let next = advance(vm, s, i as usize, unicode);
    vm.set(r, names::LAST_INDEX.into(), Value::index(next))
}

fn symbol_match_all(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (r, s) = string_arg(vm, a)?;
    let flags = flag_text(vm, r)?;
    let c = vm.get(r, names::CONSTRUCTOR.into())?;
    let f = vm.str(&flags);
    let c = if vm.is_constructor(c) { c } else { vm.get_str(Value::object(vm.realm.global), "RegExp")? };
    let copy = vm.construct(c, &[r, f], c)?;
    let i = vm.get(r, names::LAST_INDEX.into())?;
    let i = vm.to_length(i)?;
    vm.set(copy, names::LAST_INDEX.into(), Value::num(i))?;
    let state = IterState::RegExpMatches {
        regexp: copy,
        string: s,
        global: flags.contains('g'),
        unicode: flags.contains(['u', 'v']),
        done: false,
    };
    let p = vm.realm.regexp_iterator_proto;
    Ok(Value::object(vm.heap.new_object(Some(p), Kind::Iter(Box::new(state)))))
}

/// Advances a `matchAll` iterator.
pub(super) fn next_match(vm: &mut Vm, it: ObjId) -> JsResult<Option<Value>> {
    let (r, s, global, unicode) = match &vm.heap[it].kind {
        Kind::Iter(st) => match **st {
            IterState::RegExpMatches { regexp, string, global, unicode, done: false } => {
                (regexp, string, global, unicode)
            }
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    let m = exec(vm, r, s)?;
    if m.is_null() || !global {
        if let Kind::Iter(st) = &mut vm.heap[it].kind {
            if let IterState::RegExpMatches { done, .. } = &mut **st {
                *done = true;
            }
        }
    }
    if m.is_null() {
        return Ok(None);
    }
    if global {
        let t = vm.get(m, PropKey::Index(0))?;
        let t = vm.to_str(t)?;
        if vm.heap[t].len() == 0 {
            bump_last_index(vm, r, s, unicode)?;
        }
    }
    Ok(Some(m))
}

fn symbol_search(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (r, s) = string_arg(vm, a)?;
    if let Some(o) = pristine(vm, r) {
        let sticky = flags_of(vm, o).is_some_and(|f| f.sticky);
        let hit = run(vm, o, s, 0, sticky)?;
        return Ok(if hit { Value::uint(vm.scratch.captures()[0]) } else { Value::int(-1) });
    }
    let old = vm.get(r, names::LAST_INDEX.into())?;
    vm.set(r, names::LAST_INDEX.into(), Value::ZERO)?;
    let m = exec(vm, r, s)?;
    vm.set(r, names::LAST_INDEX.into(), old)?;
    if m.is_null() { Ok(Value::int(-1)) } else { vm.get(m, names::INDEX.into()) }
}

fn symbol_split(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (r, s) = string_arg(vm, a)?;
    let limit = a.get(vm, 1);
    let limit = if limit.is_undefined() { u32::MAX } else { vm.to_uint32(limit)? } as usize;
    // A copy is used so that `lastIndex` of the original stays untouched.
    let inner = match r.as_object().map(|o| &vm.heap[o].kind) {
        Some(Kind::RegExp(d)) => (d.source, d.flags, d.program.clone()),
        _ => return vm.type_error("not a regular expression"),
    };
    if limit == 0 {
        return Ok(vm.new_array(Vec::new()));
    }
    let p = vm.realm.regexp_proto;
    let copy = vm.new_regexp(p, inner.0, inner.1, inner.2);
    let Some(o) = copy.as_object() else { return Ok(copy) };
    let len = vm.heap[s].len();
    if len == 0 {
        let hit = run(vm, o, s, 0, true)?;
        return Ok(vm.new_array(if hit { Vec::new() } else { vec![Value::string(s)] }));
    }
    let mut out = Vec::new();
    let (mut last, mut at) = (0, 0);
    while at < len && run(vm, o, s, at, false)? {
        let caps = vm.scratch.captures().to_vec();
        let (start, end) = (caps[0] as usize, caps[1] as usize);
        if start >= len {
            break;
        }
        if end == last || (start == end && start == last) {
            // An empty match right after the previous piece splits nothing.
            at = advance(vm, s, at.max(start), inner.1.full_unicode());
            continue;
        }
        out.push(Value::string(vm.heap.substr(s, last, start)));
        if out.len() >= limit {
            return Ok(vm.new_array(out));
        }
        last = end;
        for c in caps[2..].chunks(2) {
            out.push(group_value(vm, s, c[0], c[1]));
            if out.len() >= limit {
                return Ok(vm.new_array(out));
            }
        }
        at = if start == end { advance(vm, s, end, inner.1.full_unicode()) } else { end };
    }
    out.push(Value::string(vm.heap.substr(s, last, len)));
    Ok(vm.new_array(out))
}

/// Expands `$1`, `$&`, `$<name>` and friends into `out`. `named` lists the
/// capture range of each group name.
pub(super) fn expand(
    out: &mut StrBuf,
    template: StrView<'_>,
    s: StrView<'_>,
    caps: &[u32],
    named: &[(String, Option<(u32, u32)>)],
) {
    let n = template.len();
    let groups = caps.len() / 2;
    let digit = |i: usize| template.get(i).filter(|u| (48..58).contains(u)).map(|u| u as usize - 48);
    let mut i = 0;
    while i < n {
        let Some(d) = template.find(StrView::Latin1(b"$"), i) else {
            out.push_view(template.slice(i, n));
            return;
        };
        out.push_view(template.slice(i, d));
        i = d + 1;
        let push_group = |out: &mut StrBuf, g: usize| {
            if caps[g * 2] != UNSET {
                out.push_view(s.slice(caps[g * 2] as usize, caps[g * 2 + 1] as usize));
            }
        };
        match template.get(i).and_then(|u| char::from_u32(u as u32)) {
            Some('$') => {
                out.push_unit(b'$' as u16);
                i += 1;
            }
            Some('&') => {
                push_group(out, 0);
                i += 1;
            }
            Some('`') => {
                out.push_view(s.slice(0, caps[0] as usize));
                i += 1;
            }
            Some('\'') => {
                out.push_view(s.slice((caps[1] as usize).min(s.len()), s.len()));
                i += 1;
            }
            Some('0'..='9') => {
                let one = digit(i).unwrap_or(0);
                let two = digit(i + 1).map(|d| one * 10 + d);
                match two.filter(|&g| g >= 1 && g < groups) {
                    Some(g) => {
                        push_group(out, g);
                        i += 2;
                    }
                    None if one >= 1 && one < groups => {
                        push_group(out, one);
                        i += 1;
                    }
                    None => out.push_unit(b'$' as u16),
                }
            }
            Some('<') if !named.is_empty() => match template.find(StrView::Latin1(b">"), i) {
                Some(end) => {
                    let name = template.slice(i + 1, end).to_rust();
                    if let Some((_, Some((a, b)))) = named.iter().find(|g| g.0 == name) {
                        out.push_view(s.slice(*a as usize, *b as usize));
                    }
                    i = end + 1;
                }
                None => out.push_unit(b'$' as u16),
            },
            _ => out.push_unit(b'$' as u16),
        }
    }
}

fn symbol_replace(vm: &mut Vm, a: Args) -> JsResult<Value> {
    let (r, s) = string_arg(vm, a)?;
    let with = a.get(vm, 1);
    let func = vm.is_callable(with);
    let template = if func { names::EMPTY } else { vm.to_str(with)? };
    vm.protect(Value::string(template));
    let Some(o) = pristine(vm, r) else { return replace_generic(vm, r, s, with, func, template) };
    let Some(flags) = flags_of(vm, o) else { return Ok(Value::string(s)) };
    let mut buf = StrBuf::new();
    let mut last = 0usize;
    let mut one = |vm: &mut Vm, caps: &[u32]| -> JsResult<()> {
        let start = caps[0] as usize;
        buf.push_view(vm.heap.view(s).slice(last, start));
        last = caps[1] as usize;
        if func {
            let groups: Vec<Value> = caps.chunks(2).map(|c| group_value(vm, s, c[0], c[1])).collect();
            let named = named_groups(vm, o, &mut |_, i| groups[i]);
            let mut args = groups;
            args.push(Value::index(start));
            args.push(Value::string(s));
            if !named.is_undefined() {
                args.push(named);
            }
            let v = vm.call_open(with, Value::UNDEFINED, &args)?;
            let v = vm.to_str(v)?;
            buf.push_view(vm.heap.view(v));
        } else {
            let Kind::RegExp(d) = &vm.heap[o].kind else { return Ok(()) };
            let program = d.program.clone();
            let range = |g: &u32| {
                let g = *g as usize * 2;
                (caps[g] != UNSET).then(|| (caps[g], caps[g + 1]))
            };
            let named: Vec<_> = program.names.iter().map(|(n, l)| (n.clone(), l.iter().find_map(range))).collect();
            vm.heap.flatten(s);
            vm.heap.flatten(template);
            expand(&mut buf, vm.heap[template].view(), vm.heap[s].view(), caps, &named);
        }
        if buf.len() > MAX_LEN {
            return vm.range_error("Invalid string length");
        }
        Ok(())
    };
    if flags.global {
        each_match(vm, o, s, &mut one)?;
    } else if match_at_last_index(vm, o, s)? {
        let caps = vm.scratch.captures().to_vec();
        one(vm, &caps)?;
    }
    if last == 0 && buf.is_empty() {
        // Nothing was replaced, or a leading match by nothing.
        let n = vm.heap[s].len();
        return Ok(Value::string(vm.heap.substr(s, 0, n)));
    }
    let v = vm.heap.view(s);
    buf.push_view(v.slice(last, v.len()));
    Ok(Value::string(vm.heap.str_from_buf(buf)))
}

/// Replacement by way of an overridden `exec`.
fn replace_generic(vm: &mut Vm, r: Value, s: StrId, with: Value, func: bool, template: StrId) -> JsResult<Value> {
    let flags = flag_text(vm, r)?;
    let global = flags.contains('g');
    if global {
        vm.set(r, names::LAST_INDEX.into(), Value::ZERO)?;
    }
    let mut results = Vec::new();
    loop {
        let m = exec(vm, r, s)?;
        if m.is_null() {
            break;
        }
        results.push(m);
        if !global {
            break;
        }
        let t = vm.get(m, PropKey::Index(0))?;
        let t = vm.to_str(t)?;
        if vm.heap[t].len() == 0 {
            bump_last_index(vm, r, s, flags.contains(['u', 'v']))?;
        }
    }
    let mut buf = StrBuf::new();
    let mut next = 0usize;
    let len = vm.heap[s].len();
    for m in results {
        let n = (vm.length_of(m)? as usize).max(1);
        let mut groups = Vec::with_capacity(n);
        for i in 0..n {
            let g = vm.get(m, PropKey::Index(i as u32))?;
            groups.push(if g.is_undefined() && i > 0 { g } else { Value::string(vm.to_str(g)?) });
        }
        let index = vm.get(m, names::INDEX.into())?;
        let position = vm.to_integer(index)?.clamp(0.0, len as f64) as usize;
        let named = vm.get(m, names::GROUPS.into())?;
        let matched = groups[0].as_string().map_or(0, |g| vm.heap[g].len());
        let text = if func {
            let mut args = groups;
            args.push(Value::index(position));
            args.push(Value::string(s));
            if !named.is_undefined() {
                args.push(named);
            }
            let v = vm.call(with, Value::UNDEFINED, &args)?;
            vm.to_str(v)?
        } else {
            // Lay the pieces out in one string so the common expansion applies.
            let mut joined = StrBuf::new();
            joined.push_view(vm.heap.view(s));
            let mut caps = vec![position as u32, (position + matched) as u32];
            for g in &groups[1..] {
                match g.as_string() {
                    Some(g) => {
                        caps.push(joined.len() as u32);
                        joined.push_view(vm.heap.view(g));
                        caps.push(joined.len() as u32);
                    }
                    None => caps.extend([UNSET, UNSET]),
                }
            }
            let mut out = StrBuf::new();
            vm.heap.flatten(template);
            // `$'` must not see the appended pieces.
            let t = vm.heap[template].view();
            if t.find(StrView::Latin1(b"$'"), 0).is_some() {
                vm.heap.flatten(s);
                expand(&mut out, vm.heap[template].view(), vm.heap[s].view(), &caps[..2], &[]);
            } else {
                expand(&mut out, t, joined.view(), &caps, &[]);
            }
            vm.heap.str_from_buf(out)
        };
        if position >= next {
            buf.push_view(vm.heap.view(s).slice(next, position));
            buf.push_view(vm.heap.view(text));
            next = position + matched;
        }
    }
    if next < len {
        buf.push_view(vm.heap.view(s).slice(next, len));
    }
    Ok(Value::string(vm.heap.str_from_buf(buf)))
}
